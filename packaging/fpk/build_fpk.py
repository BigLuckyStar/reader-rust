#!/usr/bin/env python3
"""Build fnOS FPK packages for reader-rust (native musl or Docker) and fix Unix permissions.

Usage (Windows / Linux):
  python packaging/fpk/build_fpk.py --kind native --build-binary
  python packaging/fpk/build_fpk.py --kind docker
  python packaging/fpk/build_fpk.py --kind all --build-binary

Notes:
- Windows fnpack packs files with mode 0o666 (no exec bit). This script post-processes the
  unsigned .fpk tar.gz (and inner app.tgz) to restore 0o755 on cmd/* and server binaries.
- Signing is skipped by default (--nosign, for local manual install on fnOS). Pass
  --signed --key ... --cert ... to produce a signed package (do so on Linux for best results).
"""
import argparse
import io
import json
import os
import platform
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

FPK_DIR = Path(__file__).resolve().parent
REPO_ROOT = FPK_DIR.parent.parent
DIST_DIR = REPO_ROOT / "dist-fpk"
TOOLS_DIR = FPK_DIR / ".tools"

CMD_FILES = [
    "main",
    "install_init",
    "install_callback",
    "uninstall_init",
    "uninstall_callback",
    "upgrade_init",
    "upgrade_callback",
    "config_init",
    "config_callback",
]


def find_or_download_fnpack() -> Path:
    env_fnpack = os.environ.get("FNPACK")
    if env_fnpack and Path(env_fnpack).is_file():
        return Path(env_fnpack)
    on_path = shutil.which("fnpack") or shutil.which("fnpack.exe")
    if on_path:
        return Path(on_path)
    system = platform.system().lower()
    machine = platform.machine().lower()
    arch = "amd64" if machine in ("x86_64", "amd64") else "arm"
    suffix = "windows-amd64" if system == "windows" else f"{system}-{arch}"
    dest = TOOLS_DIR / ("fnpack.exe" if system == "windows" else "fnpack")
    if not dest.is_file():
        import urllib.request

        dest.parent.mkdir(parents=True, exist_ok=True)
        url = f"https://static2.fnnas.com/fnpack/fnpack-1.3.4-{suffix}"
        print(f"[fnpack] Downloading {url} -> {dest}")
        urllib.request.urlretrieve(url, dest)
        dest.chmod(0o755)
    return dest


def read_manifest(src_dir: Path) -> dict:
    meta = {}
    for line in (src_dir / "manifest").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        meta[k.strip()] = v.strip()
    return meta


def stage_native(src_dir: Path, binary_path: Path | None, build_binary: bool, zig_dir: Path | None):
    if binary_path is None:
        binary_path = REPO_ROOT / "target" / "x86_64-unknown-linux-musl" / "release" / "reader-rust"
    if build_binary or not binary_path.is_file():
        env = os.environ.copy()
        if zig_dir:
            env["PATH"] = str(zig_dir) + os.pathsep + env.get("PATH", "")
        elif Path(r"D:\tools\zig\zig.exe").is_file():
            env["PATH"] = r"D:\tools\zig" + os.pathsep + env.get("PATH", "")
        print("[native] Running cargo zigbuild --release --target x86_64-unknown-linux-musl ...")
        subprocess.run(
            ["cargo", "zigbuild", "--release", "--target", "x86_64-unknown-linux-musl"],
            cwd=REPO_ROOT,
            env=env,
            check=True,
        )
    server_dir = src_dir / "app" / "server"
    www_dir = src_dir / "app" / "www"
    server_dir.mkdir(parents=True, exist_ok=True)
    if www_dir.exists():
        shutil.rmtree(www_dir)
    shutil.copy2(binary_path, server_dir / "reader-rust")
    shutil.copytree(REPO_ROOT / "frontend" / "dist", www_dir)
    print(f"[native] Staged binary ({(server_dir / 'reader-rust').stat().st_size / 1024 / 1024:.1f} MiB) and frontend dist")


def build_frontend(skip_frontend: bool):
    if skip_frontend:
        return
    print("[frontend] npm install && npm run build ...")
    npm = "npm.cmd" if platform.system().lower() == "windows" else "npm"
    subprocess.run([npm, "install"], cwd=REPO_ROOT / "frontend", check=True)
    subprocess.run([npm, "run", "build"], cwd=REPO_ROOT / "frontend", check=True)


def _clean_text(data: bytes, normalize_lf: bool) -> bytes:
    if data.startswith(b"\xef\xbb\xbf"):
        data = data[3:]
    if normalize_lf:
        data = data.replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    return data


def _rewrite_tar_bytes(raw: bytes, mode: str, is_app_tgz: bool) -> bytes:
    """Rebuild tar.gz with Unix permissions, LF text files, and no .DS_Store."""
    in_buf = io.BytesIO(raw)
    with tarfile.open(fileobj=in_buf, mode="r:*") as tin:
        items = []
        for m in tin.getmembers():
            name = m.name[2:] if m.name.startswith("./") else m.name
            if not name or name == ".":
                continue
            parts = name.split("/")
            if any(p == ".DS_Store" for p in parts):
                continue
            # Avoid hardlinks/symlinks surprises in simple app packages
            if not (m.isdir() or m.isfile()):
                continue
            data = tin.extractfile(m).read() if m.isfile() else None

            rel_for_mode = name
            if is_app_tgz:
                exec_file = name.startswith("server/") and name != "ui/config"
            else:
                exec_file = len(parts) == 2 and parts[0] == "cmd"

            is_text = False
            if name == "manifest" or name.startswith(("cmd/", "wizard/", "config/")) or name.endswith("ui/config"):
                is_text = True
            if is_app_tgz and (name.startswith("www/") or name.startswith("ui/")) and name.endswith((".html", ".js", ".css", ".json", ".svg")):
                is_text = True

            if data is not None and is_text:
                data = _clean_text(data, True)

            if m.isdir():
                mode_bits = 0o755
            elif exec_file:
                mode_bits = 0o755
            else:
                mode_bits = 0o644
            items.append((name, m.isdir(), data, mode_bits))

    out_buf = io.BytesIO()
    # PAX format is standard for tarfile; use GNU_FORMAT for maximum compatibility with fnOS busybox/GNU tar
    with tarfile.open(fileobj=out_buf, mode="w:gz", format=tarfile.GNU_FORMAT) as tout:
        for name, is_dir, data, mode_bits in items:
            ti = tarfile.TarInfo(name + ("/" if is_dir and not name.endswith("/") else ""))
            ti.type = tarfile.DIRTYPE if is_dir else tarfile.REGTYPE
            ti.mode = mode_bits
            ti.uid = 0
            ti.gid = 0
            ti.uname = ""
            ti.gname = ""
            ti.mtime = 0
            if is_dir:
                ti.size = 0
                tout.addfile(ti)
            else:
                ti.size = len(data)
                tout.addfile(ti, io.BytesIO(data))
    return out_buf.getvalue()


def fix_fpk_permissions(fpk_path: Path):
    raw = fpk_path.read_bytes()
    tin = tarfile.open(fileobj=io.BytesIO(raw), mode="r:*")
    entries = []
    for m in tin.getmembers():
        name = m.name[2:] if m.name.startswith("./") else m.name
        if not name or name == "." or any(p == ".DS_Store" for p in name.split("/")):
            continue
        data = tin.extractfile(m).read() if m.isfile() else None
        entries.append((name, m.isdir(), data))
    tin.close()

    out_buf = io.BytesIO()
    with tarfile.open(fileobj=out_buf, mode="w:gz", format=tarfile.GNU_FORMAT) as tout:
        for name, is_dir, data in entries:
            ti = tarfile.TarInfo(name + ("/" if is_dir and not name.endswith("/") else ""))
            ti.uid = 0
            ti.gid = 0
            ti.uname = ""
            ti.gname = ""
            if is_dir:
                ti.type = tarfile.DIRTYPE
                ti.mode = 0o755
                ti.size = 0
                tout.addfile(ti)
            else:
                if name == "app.tgz":
                    data = _rewrite_tar_bytes(data, "r:gz", is_app_tgz=True)
                    ti.mode = 0o644
                elif name.startswith("cmd/"):
                    data = _clean_text(data, True)
                    ti.mode = 0o755
                elif name == "manifest" or name.startswith(("wizard/", "config/")):
                    data = _clean_text(data, True)
                    ti.mode = 0o644
                else:
                    ti.mode = 0o644
                ti.mtime = 0
                ti.size = len(data)
                tout.addfile(ti, io.BytesIO(data))
    fpk_path.write_bytes(out_buf.getvalue())


def verify_elf_static(binary_data: bytes):
    if binary_data[:4] != b"\x7fELF":
        raise AssertionError("Server binary is not an ELF executable")
    ei_class = binary_data[4]
    machine = struct.unpack_from("<H", binary_data, 18)[0]
    if ei_class != 2 or machine != 62:
        raise AssertionError(f"Expected ELF64 x86-64, got class={ei_class} machine={machine}")
    # Check program headers for PT_INTERP (dynamic loader) -> should be absent for static musl
    e_phoff = struct.unpack_from("<Q", binary_data, 32)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", binary_data, 54)
    interp = False
    for i in range(e_phnum):
        p_type = struct.unpack_from("<I", binary_data, e_phoff + i * e_phentsize)[0]
        if p_type == 3:  # PT_INTERP
            interp = True
    if interp:
        raise AssertionError("Binary has PT_INTERP (dynamic linking) — expected static musl binary")
    return True


def verify_fpk(fpk_path: Path):
    with tarfile.open(fpk_path, "r:gz") as t:
        names = [m.name.rstrip("/") for m in t.getmembers()]
        by_name = {m.name.rstrip("/"): m for m in t.getmembers()}
        for req in ["manifest", "app.tgz", "config/privilege", "config/resource", "ICON.PNG", "ICON_256.PNG"]:
            assert req in by_name, f"Missing required entry: {req}"
        for c in CMD_FILES:
            m = by_name.get(f"cmd/{c}")
            assert m is not None, f"Missing cmd/{c}"
            assert m.mode & 0o111, f"cmd/{c} is not executable (mode={oct(m.mode)})"
            data = t.extractfile(m).read()
            assert not data.startswith(b"\xef\xbb\xbf") and b"\r\n" not in data, f"Bad line endings/BOM in cmd/{c}"

        assert any(n == "wizard" or n.startswith("wizard/") for n in names), "Missing wizard dir in FPK"

        manifest_txt = t.extractfile("manifest").read().decode("utf-8")
        meta = {}
        for line in manifest_txt.splitlines():
            if "=" in line and not line.strip().startswith("#"):
                k, v = line.split("=", 1)
                meta[k.strip()] = v.strip()
        for k in ("appname", "version", "display_name", "platform", "source"):
            assert k in meta, f"manifest missing {k}"

        json.loads(t.extractfile("config/privilege").read().decode("utf-8"))
        resource = json.loads(t.extractfile("config/resource").read().decode("utf-8"))

        app_bytes = t.extractfile("app.tgz").read()
        with tarfile.open(fileobj=io.BytesIO(app_bytes), mode="r:*") as ta:
            ta_names = {m.name.lstrip("./") for m in ta.getmembers()}
            assert "ui/config" in ta_names, "app.tgz missing ui/config"
            ui_conf = json.loads(ta.extractfile("ui/config").read().decode("utf-8"))
            url_map = ui_conf.get(".url", {})
            launch = meta.get("desktop_applaunchname", "")
            if launch:
                assert launch in url_map, f"desktop_applaunchname {launch} not in ui/config"
                assert launch.startswith(meta["appname"]), "ui/config key must start with appname"
            if "server/reader-rust" in ta_names:
                sm = next(m for m in ta.getmembers() if m.name.lstrip("./") == "server/reader-rust")
                assert sm.mode & 0o111, f"server binary not executable: {oct(sm.mode)}"
                verify_elf_static(ta.extractfile(sm).read())
                return "native", sm.size
            assert "docker/docker-compose.yaml" in ta_names, "docker FPK missing docker-compose.yaml"
            return "docker", None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--kind", choices=["native", "docker", "all"], default="all")
    ap.add_argument("--build-binary", action="store_true", help="Run cargo zigbuild for native musl binary")
    ap.add_argument("--binary", type=Path, default=None, help="Path to prebuilt x86_64 musl binary")
    ap.add_argument("--zig-dir", type=Path, default=None, help="Directory containing zig binary")
    ap.add_argument("--skip-frontend", action="store_true")
    ap.add_argument("--fnpack", type=Path, default=None)
    ap.add_argument("--signed", action="store_true")
    ap.add_argument("--key", type=str, default=None)
    ap.add_argument("--cert", type=str, default=None)
    args = ap.parse_args()

    kinds = ["native", "docker"] if args.kind == "all" else [args.kind]
    if "native" in kinds:
        build_frontend(args.skip_frontend)
        stage_native(FPK_DIR / "native", args.binary, args.build_binary, args.zig_dir)

    fnpack = args.fnpack or find_or_download_fnpack()
    DIST_DIR.mkdir(parents=True, exist_ok=True)
    results = []

    for kind in kinds:
        src_dir = FPK_DIR / kind
        meta = read_manifest(src_dir)
        arch_tag = "x86" if meta.get("platform", "x86") == "x86" else meta.get("platform", "x86")
        with tempfile.TemporaryDirectory(prefix=f"fpk-build-{kind}-") as tmp:
            cmd = [str(fnpack), "build", "--directory", str(src_dir)]
            if args.signed:
                if args.key:
                    cmd += ["--key", args.key]
                if args.cert:
                    cmd += ["--cert", args.cert]
            else:
                cmd += ["--nosign"]
            print(f"[{kind}] {' '.join(cmd)}")
            subprocess.run(cmd, cwd=tmp, check=True)
            produced = Path(tmp) / f"{meta['appname']}.fpk"
            assert produced.is_file(), f"fnpack did not produce {produced}"
            fix_fpk_permissions(produced)
            suffix = "native" if kind == "native" else "docker"
            out_name = f"{meta['appname']}_{meta['version']}_{arch_tag}-{suffix}.fpk"
            out_path = DIST_DIR / out_name
            shutil.copy2(produced, out_path)

        fkind, bin_size = verify_fpk(out_path)
        results.append((kind, out_path, out_path.stat().st_size, bin_size))
        print(f"[{kind}] Verified OK -> {out_path} ({out_path.stat().st_size / 1024 / 1024:.2f} MiB)")

    return results


if __name__ == "__main__":
    main()
