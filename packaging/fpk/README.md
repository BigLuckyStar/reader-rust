# 飞牛 fnOS FPK 打包说明（reader-rust）

本目录提供两种飞牛应用中心 `.fpk` 安装包模板，均已用官方 `fnpack` 1.3.4 打包并通过结构校验。

| 版本 | 包名（appname） | 原理 | 优点 | 前提条件 |
|---|---|---|---|---|
| **原生版（推荐）** | `reader-rust` | `x86_64-unknown-linux-musl` 静态二进制 + 内置前端 `dist`，由 `cmd/main` 原生拉起 | 不依赖 Docker、无需在 NAS 上拉镜像；应用中心启停按钮真实可控；包体约 8.5 MB | x86_64 机型（Intel/AMD），fnOS ≥ 1.1.8 |
| **Docker 版** | `reader-rust-docker` | `app/docker/docker-compose.yaml` 编排官方镜像 `givenge/reader-rust:latest` | 包极小（约 10 KB），跟随上游镜像更新 | 已启用飞牛 Docker，且 NAS 能从 Docker Hub 拉取镜像 |

两个包 `appname` 不同、默认端口不同（原生默认 `8080`，Docker 默认 `8081`），可以共存；`platform` 均为 `x86`。

## 安装与使用

1. 打开飞牛 **应用中心 → 右上角「设置 / 手动安装」→ 上传 FPK**（或直接将 `.fpk` 拖入应用中心页面），选择本地 `.fpk` 文件。
2. 这两个包默认是 `--nosign` **未签名调试包**，安装时若弹出“第三方应用 / 未签名”提示，确认继续安装即可（不会自动推送到官方商店）。
3. 安装向导中可修改 **服务端口**（默认 8080 / 8081）。
4. 安装完成后点击桌面图标 **Reader Rust**（或直接浏览器访问 `http://<NAS_IP>:<端口>/`）。
   - 桌面图标固定指向默认端口（原生版 8080、Docker 版 8081）。如果在向导里改成了非默认端口，请直接用 `http://<NAS_IP>:<新端口>/` 访问（这样可避免 `${wizard_port}` 变量在原生应用桌面入口中不被解析的问题）。
5. **首次打开的「注册」页面里注册的第一个账号自动成为管理员**（源码无默认密码账号）。建议立即注册管理员后再开放给其他用户。

### 实机验证结论（已在 fnOS x86_64，内核 6.18 / appcenter-cli 1.0.3 实测）

- 原生版通过 `appcenter-cli install-fpk` 安装成功，应用中心显示 `Reader Rust`（`running`），桌面入口和桌面快捷方式均已注册。
- 进程以独立应用用户 `reader-rust`（非 root）运行；`stop` → `start` 后端口与进程状态正确切换。
- `http://<NAS_IP>:8080/health` 返回 200，前端首页正常返回，SQLite 数据库位于 `/vol1/@appdata/reader-rust/storage/reader.db`。
- 注意 `appcenter-cli` 的 CLI 限制：
  - `install-fpk` **只做首次安装**，若同名应用已安装会直接提示 `Application [...] is installed.` 跳过（不会覆盖升级）。后续升级新版本请在 **应用中心网页里手动上传安装新版本 FPK** 完成覆盖升级。
  - `appcenter-cli uninstall` 对本类手动安装包会提示 `please uninstall it from Web UI`，**卸载请在应用中心网页操作**（卸载向导中可选是否删除书籍与数据库数据）。

### 数据位置（原生版）

- 数据库、缓存、上传的本地书籍：`@appdata/reader-rust/storage`（环境变量 `TRIM_PKGVAR` 下，例如 `/vol1/@appdata/reader-rust/storage`）
- 日志：`@appdata/reader-rust/server.log`
- 运行配置（端口）：`@appconf/reader-rust/settings.conf`
- 文件管理共享目录：`应用文件/reader-rust`（`data-share`）
- 卸载时默认保留数据；在卸载向导中选择「删除全部应用数据」才会清除 `storage` 目录。

### 本地书导入（支持直接浏览 NAS 目录）

书架页点击 **「导入本地书」** 会弹出导入窗口，包含三个标签页：
- **从 NAS 目录选择**：直接浏览 NAS 服务端目录。支持多选文件导入、点击每个子目录右侧的「导入目录」一键导入该目录、点击「导入当前目录全部书籍」整目录导入（可勾选是否包含子文件夹，单次上限 2000 个，超出会明确提示截断）。导入采用复制方式到应用存储，不改动原文件。
- **自动导入目录**：添加 NAS 目录到自动同步列表后，服务后台按设定间隔（默认 1 分钟，可设 15 秒～15 分钟）自动扫描目录（可勾选包含子文件夹），发现新放入或修改过的 TXT / EPUB 会自动导入到添加者的书架：
  - 可选择添加时先导入目录内已有书籍，或仅导入之后新增的文档；
  - 已导入过的未变化文件不会重复导入；正在通过 SMB 等拷贝中的文件会等写入完成后的下一次扫描再导入；
  - 支持随时暂停/恢复、调整扫描间隔、手动「立即扫描」（会重试上次失败的文件）及移除目录。移除自动同步目录不会删除已导入的书。
- **从本机上传**：保留原有通过浏览器从当前电脑/手机选择文件上传的方式，并支持一次多选多个文件。

### 数据位置（Docker 版）

- Docker 命名卷 `reader-rust-storage` → 容器内 `/app/storage`，卸载应用后数据卷默认保留。

## 一键重新打包（在 Windows 开发机上即可）

脚本：`packaging/fpk/build_fpk.py`

依赖（首次构建已在本机准备）：
- Rust + `rustup target add x86_64-unknown-linux-musl`
- `cargo install cargo-zigbuild --version 0.19.7 --locked`
- 便携版 Zig 0.13（默认找 `D:\tools\zig`，也可用 `--zig-dir` 指定）——用于给 musl 提供 C 交叉编译器（QuickJS / SQLite / ring）
- Node.js（构建前端 `frontend/dist`）
- Python 3
- 官方 `fnpack`（不传 `--fnpack` 时自动下载到 `packaging/fpk/.tools/`）

常用命令（在项目根目录执行）：

```bash
# 原生版 + Docker 版一起打包（原生版自动执行前端构建和 musl 交叉编译）
python packaging/fpk/build_fpk.py --kind all --build-binary

# 已编译好 musl 二进制时，只重新打包（跳过前端与 Rust 编译）
python packaging/fpk/build_fpk.py --kind all --skip-frontend

# 单独打 Docker 版
python packaging/fpk/build_fpk.py --kind docker --skip-frontend
```

产物输出到项目根目录的 `dist-fpk/`。

### 为什么 `build_fpk.py` 要后处理 `.fpk` 权限？

官方 Windows 版 `fnpack` 在 Windows 上打包时，tar 内的文件权限全部是 `0666`（没有可执行位），且可能混入模板自带的 `.DS_Store`。这会导致 NAS 上启动时报 `Permission denied`。

`build_fpk.py` 在调用官方 `fnpack build` 后，会重新写入 tar.gz（不改动任何签名内容，因为默认是 `--nosign` 无签名包）：
- `cmd/*` 生命周期脚本与 `app/server/reader-rust` 二进制设为 `0755`
- 目录设为 `0755`，其余普通文件设为 `0644`
- 清除 `.DS_Store`，将所有脚本与配置统一为 **UTF-8 无 BOM + LF (`\n`) 换行**
- 最后自动回读校验：ELF 架构/静态链接检查（无 `PT_INTERP`）、JSON 格式、`desktop_applaunchname` 与 `ui/config` 一致性、可执行位等。

> 如需正式上架飞牛应用商店，请在 Linux NAS 或 Linux 机器上导入开发者证书，运行 `fnpack build --signed --key developer.key --cert developer.crt` 打签名包；本机手动安装用 `--nosign` 即可。

## ARM 机型怎么办？

目前本目录配置为 `x86`。如需 ARM64（瑞芯微 RK3588 等）：
- 原生版：交叉编译目标改为 `aarch64-unknown-linux-musl`，将二进制放入 `app/server/`，并把 `manifest` 的 `platform` 改为 `arm`。
- Docker 版：官方 `givenge/reader-rust:latest-aarch64` 是 arm64 镜像（注意 `latest` 标签在 Docker Hub 上目前是 amd64 单架构），将 compose 的 `image` 改为 `givenge/reader-rust:latest-aarch64` 或对应版本 tag，并把 `platform` 改为 `arm`。
