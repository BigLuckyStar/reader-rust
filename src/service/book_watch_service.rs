use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::api::AppState;
use crate::api::handlers::{
    canonicalize_allowed_server_path, ensure_user_local_book_limit, server_book_roots,
};
use crate::error::error::AppError;
use crate::model::book::Book;
use crate::service::local_epub_book::MAX_EPUB_UPLOAD_BYTES;
use crate::service::local_txt_book::MAX_TXT_UPLOAD_BYTES;
use crate::util::time::now_ts;

const WATCH_RULES_DOC: &str = "book_dir_watch_rules";
const WATCH_INDEX_NAME: &str = "book_dir_watch_users";
const APP_NAMESPACE: &str = "_app";
pub const MAX_DIR_IMPORT_FILES: usize = 2000;
const MAX_RULES_PER_USER: usize = 30;
const MIN_INTERVAL_SECS: u64 = 10;
const MAX_INTERVAL_SECS: u64 = 86400;
const WALK_MAX_DEPTH: usize = 12;
const STILL_WRITING_SECS: i64 = 4;

static RULES_LOCK: Mutex<()> = Mutex::const_new(());

fn running_set() -> &'static StdMutex<HashSet<String>> {
    static SET: OnceLock<StdMutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| StdMutex::new(HashSet::new()))
}

fn is_running(rule_id: &str) -> bool {
    running_set()
        .lock()
        .map(|s| s.contains(rule_id))
        .unwrap_or(false)
}

struct RunningGuard {
    rule_id: String,
}

impl RunningGuard {
    fn try_acquire(rule_id: &str) -> Option<Self> {
        let mut set = running_set().lock().ok()?;
        if !set.insert(rule_id.to_string()) {
            return None;
        }
        Some(Self {
            rule_id: rule_id.to_string(),
        })
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = running_set().lock() {
            set.remove(&self.rule_id);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSig {
    pub size: u64,
    pub mtime: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedBookItem {
    pub path: String,
    pub name: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BookWatchRule {
    pub id: String,
    pub user_ns: String,
    pub path: String,
    pub recursive: bool,
    pub interval_secs: u64,
    pub enabled: bool,
    pub created_at: i64,
    pub last_scan_at: Option<i64>,
    pub last_found: u32,
    pub last_new: u32,
    pub last_failed: u32,
    pub last_error: String,
    pub last_failed_items: Vec<FailedBookItem>,
    pub imported_sigs: HashMap<String, FileSig>,
    pub failed_sigs: HashMap<String, FileSig>,
}

impl Default for BookWatchRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            user_ns: String::new(),
            path: String::new(),
            recursive: true,
            interval_secs: 60,
            enabled: true,
            created_at: now_ts(),
            last_scan_at: None,
            last_found: 0,
            last_new: 0,
            last_failed: 0,
            last_error: String::new(),
            last_failed_items: Vec::new(),
            imported_sigs: HashMap::new(),
            failed_sigs: HashMap::new(),
        }
    }
}

#[derive(Debug)]
pub struct ScanRunOutcome {
    pub found_count: usize,
    pub success_count: usize,
    pub fail_count: usize,
    pub failed: Vec<FailedBookItem>,
}

impl ScanRunOutcome {
    pub fn to_json(&self) -> Value {
        json!({
            "foundCount": self.found_count,
            "total": self.success_count + self.fail_count,
            "successCount": self.success_count,
            "failCount": self.fail_count,
            "failed": self.failed.iter().take(50).collect::<Vec<_>>(),
        })
    }
}

fn rule_to_public_json(rule: &BookWatchRule) -> Value {
    json!({
        "id": rule.id,
        "path": rule.path,
        "recursive": rule.recursive,
        "intervalSecs": rule.interval_secs,
        "enabled": rule.enabled,
        "createdAt": rule.created_at,
        "lastScanAt": rule.last_scan_at,
        "lastFound": rule.last_found,
        "lastNew": rule.last_new,
        "lastFailed": rule.last_failed,
        "lastError": rule.last_error,
        "lastFailedItems": rule.last_failed_items,
        "knownCount": rule.imported_sigs.len(),
        "running": is_running(&rule.id),
    })
}

fn normalize_interval(v: u64) -> u64 {
    v.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS)
}

fn file_sig(meta: &std::fs::Metadata) -> FileSig {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    FileSig {
        size: meta.len(),
        mtime,
    }
}

fn is_supported_book_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".txt") || lower.ends_with(".epub")
}

pub fn collect_book_files(
    dir: &Path,
    recursive: bool,
    max_files: usize,
) -> Result<(Vec<PathBuf>, bool), String> {
    let roots = server_book_roots();
    let max_depth = if recursive { WALK_MAX_DEPTH } else { 0 };
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    while let Some((cur, depth)) = stack.pop() {
        let rd = match std::fs::read_dir(&cur) {
            Ok(rd) => rd,
            Err(e) => {
                if cur == dir {
                    return Err(format!(
                        "无法读取目录 {}：{}（请在飞牛应用中心给应用授权该文件夹并重启应用）",
                        cur.display(),
                        e
                    ));
                }
                continue;
            }
        };
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_dir() {
                if recursive && depth < max_depth {
                    stack.push((entry.path(), depth + 1));
                }
            } else if ft.is_file() && is_supported_book_name(&name) {
                let raw_path = entry.path();
                let canon = std::fs::canonicalize(&raw_path).unwrap_or(raw_path);
                let canon_str = canon.to_string_lossy().to_string();
                if canonicalize_allowed_server_path(&canon_str, &roots).is_err() {
                    continue;
                }
                if seen.insert(canon.clone()) {
                    out.push(canon);
                    if out.len() >= max_files {
                        return Ok((out, true));
                    }
                }
            }
        }
    }

    out.sort_by(|a, b| {
        a.to_string_lossy()
            .to_lowercase()
            .cmp(&b.to_string_lossy().to_lowercase())
    });
    Ok((out, false))
}

pub async fn import_local_book_files(
    state: &AppState,
    user_ns: &str,
    paths: &[PathBuf],
) -> (Vec<(PathBuf, Book)>, Vec<FailedBookItem>) {
    let mut imported = Vec::new();
    let mut failed = Vec::new();

    for path in paths {
        let raw = path.to_string_lossy().to_string();
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| raw.clone());
        let lower = name.to_lowercase();
        let is_epub = lower.ends_with(".epub");
        if !is_epub && !lower.ends_with(".txt") {
            failed.push(FailedBookItem {
                path: raw,
                name,
                error: "只支持导入 .txt 或 .epub 文件".to_string(),
            });
            continue;
        }
        let size = tokio::fs::metadata(path).await.map(|m| m.len()).unwrap_or(0);
        let max_bytes = if is_epub {
            MAX_EPUB_UPLOAD_BYTES
        } else {
            MAX_TXT_UPLOAD_BYTES
        };
        if size > max_bytes as u64 {
            failed.push(FailedBookItem {
                path: raw,
                name,
                error: format!("文件超过 {}MB 大小限制", max_bytes / 1024 / 1024),
            });
            continue;
        }
        let bytes = match tokio::fs::read(path).await {
            Ok(b) => b,
            Err(e) => {
                failed.push(FailedBookItem {
                    path: raw,
                    name,
                    error: format!("读取文件失败：{e}"),
                });
                continue;
            }
        };

        let result: Result<Book, AppError> = if is_epub {
            match state
                .local_epub_book_service
                .import_epub_book(user_ns, &name, &bytes)
                .await
            {
                Ok(book) => {
                    match ensure_user_local_book_limit(state, user_ns, &book.book_url).await {
                        Ok(()) => state.book_service.save_book(user_ns, book).await,
                        Err(err) => {
                            let _ = state
                                .local_epub_book_service
                                .delete_book_files(user_ns, &book.book_url)
                                .await;
                            Err(err)
                        }
                    }
                }
                Err(e) => Err(e),
            }
        } else {
            match state
                .local_txt_book_service
                .import_txt_book(user_ns, &name, &bytes)
                .await
            {
                Ok(book) => {
                    match ensure_user_local_book_limit(state, user_ns, &book.book_url).await {
                        Ok(()) => state.book_service.save_book(user_ns, book).await,
                        Err(err) => {
                            let _ = state
                                .local_txt_book_service
                                .delete_book_files(user_ns, &book.book_url)
                                .await;
                            Err(err)
                        }
                    }
                }
                Err(e) => Err(e),
            }
        };

        match result {
            Ok(book) => imported.push((path.clone(), book)),
            Err(e) => {
                let msg = match &e {
                    AppError::BadRequest(s) | AppError::NotFound(s) => s.clone(),
                    _ => format!("{e:?}"),
                };
                failed.push(FailedBookItem {
                    path: raw,
                    name,
                    error: msg,
                });
            }
        }
    }

    (imported, failed)
}

pub async fn import_paths_with_dirs(
    state: &AppState,
    user_ns: &str,
    paths: &[String],
    recursive: bool,
) -> Result<Value, String> {
    if paths.is_empty() {
        return Err("未选择任何书籍或目录".to_string());
    }
    if paths.len() > 200 {
        return Err("单次最多指定 200 个路径，请分批导入".to_string());
    }

    let roots = server_book_roots();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut initial_failed: Vec<FailedBookItem> = Vec::new();
    let mut truncated = false;

    for raw in paths {
        let name = Path::new(raw)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| raw.clone());
        let canonical = match canonicalize_allowed_server_path(raw, &roots) {
            Ok(p) => p,
            Err(msg) => {
                initial_failed.push(FailedBookItem {
                    path: raw.clone(),
                    name,
                    error: msg,
                });
                continue;
            }
        };

        if canonical.is_dir() {
            match collect_book_files(&canonical, recursive, MAX_DIR_IMPORT_FILES) {
                Ok((found_files, capped)) => {
                    if capped {
                        truncated = true;
                    }
                    for f in found_files {
                        if files.len() >= MAX_DIR_IMPORT_FILES {
                            truncated = true;
                            break;
                        }
                        if seen_files.insert(f.clone()) {
                            files.push(f);
                        }
                    }
                }
                Err(msg) => initial_failed.push(FailedBookItem {
                    path: raw.clone(),
                    name,
                    error: msg,
                }),
            }
        } else if canonical.is_file() {
            if files.len() >= MAX_DIR_IMPORT_FILES {
                truncated = true;
            } else if seen_files.insert(canonical.clone()) {
                files.push(canonical);
            }
        }
    }

    let found_count = files.len();
    let mut imported = Vec::new();
    let mut failed = initial_failed;
    for chunk in files.chunks(50) {
        let (mut ok_items, mut err_items) = import_local_book_files(state, user_ns, chunk).await;
        imported.append(&mut ok_items);
        failed.append(&mut err_items);
    }

    let books_value: Vec<Value> = imported
        .into_iter()
        .map(|(_, b)| serde_json::to_value(b).unwrap_or_default())
        .collect();
    let total = books_value.len() + failed.len();

    Ok(json!({
        "total": total,
        "foundCount": found_count,
        "truncated": truncated,
        "successCount": books_value.len(),
        "failCount": failed.len(),
        "books": books_value,
        "failed": failed,
    }))
}

async fn load_user_rules(state: &AppState, user_ns: &str) -> Result<Vec<BookWatchRule>, AppError> {
    state
        .json_document_service
        .read_list::<BookWatchRule>(user_ns, WATCH_RULES_DOC)
        .await
}

async fn save_user_rules(
    state: &AppState,
    user_ns: &str,
    rules: &[BookWatchRule],
) -> Result<(), AppError> {
    state
        .json_document_service
        .write_list(user_ns, WATCH_RULES_DOC, &rules.to_vec())
        .await
}

async fn update_watch_index(state: &AppState) -> Result<(), AppError> {
    let mut index = state
        .json_document_service
        .read_list::<String>(APP_NAMESPACE, WATCH_INDEX_NAME)
        .await
        .unwrap_or_default();
    let mut changed = false;
    // Ensure users with rules are in index; prune users with no rules
    for u in index.clone() {
        let rules = load_user_rules(state, &u).await.unwrap_or_default();
        if rules.is_empty() {
            index.retain(|x| x != &u);
            changed = true;
        }
    }
    if changed {
        state
            .json_document_service
            .set_value(APP_NAMESPACE, WATCH_INDEX_NAME, &index)
            .await?;
    }
    Ok(())
}

pub async fn list_user_rules_json(
    state: &AppState,
    user_ns: &str,
) -> Result<Vec<Value>, AppError> {
    let rules = load_user_rules(state, user_ns).await?;
    let mut out: Vec<Value> = rules.iter().map(rule_to_public_json).collect();
    out.sort_by_key(|v| v.get("createdAt").and_then(|t| t.as_i64()).unwrap_or(0));
    Ok(out)
}

pub async fn add_watch_rule(
    state: &AppState,
    user_ns: &str,
    raw_path: &str,
    recursive: bool,
    interval_secs: u64,
    enabled: bool,
    import_existing: bool,
) -> Result<(Value, Option<ScanRunOutcome>), AppError> {
    let roots = server_book_roots();
    let canonical = canonicalize_allowed_server_path(raw_path, &roots).map_err(AppError::BadRequest)?;
    if !canonical.is_dir() {
        return Err(AppError::BadRequest("指定路径不是目录".to_string()));
    }
    let canon_str = canonical.to_string_lossy().to_string();

    let rule_id = format!("w{}", uuid_like_id());
    {
        let _guard = RULES_LOCK.lock().await;
        let mut rules = load_user_rules(state, user_ns).await?;
        if rules.iter().any(|r| r.path == canon_str) {
            return Err(AppError::BadRequest("该目录已在自动导入目录列表中".to_string()));
        }
        if rules.len() >= MAX_RULES_PER_USER {
            return Err(AppError::BadRequest(format!(
                "每个账号最多添加 {MAX_RULES_PER_USER} 个自动导入目录"
            )));
        }

        let mut imported_sigs = HashMap::new();
        if !import_existing {
            // Baseline existing files so only new/changed files get auto-imported later
            if let Ok((existing, _)) = collect_book_files(&canonical, recursive, MAX_DIR_IMPORT_FILES) {
                for f in existing {
                    if let Ok(meta) = std::fs::metadata(&f) {
                        imported_sigs.insert(f.to_string_lossy().to_string(), file_sig(&meta));
                    }
                }
            }
        }

        let now = now_ts();
        rules.push(BookWatchRule {
            id: rule_id.clone(),
            user_ns: user_ns.to_string(),
            path: canon_str,
            recursive,
            interval_secs: normalize_interval(interval_secs),
            enabled,
            created_at: now,
            last_scan_at: if import_existing { None } else { Some(now) },
            imported_sigs,
            ..Default::default()
        });

        // Ensure index contains user
        let mut index = state
            .json_document_service
            .read_list::<String>(APP_NAMESPACE, WATCH_INDEX_NAME)
            .await
            .unwrap_or_default();
        if !index.iter().any(|u| u == user_ns) {
            index.push(user_ns.to_string());
            state
                .json_document_service
                .set_value(APP_NAMESPACE, WATCH_INDEX_NAME, &index)
                .await?;
        }
        save_user_rules(state, user_ns, &rules).await?;
    }

    let mut initial_outcome = None;
    if import_existing {
        let outcome = run_rule_scan(state, user_ns, &rule_id, false, false)
            .await
            .map_err(AppError::BadRequest)?;
        initial_outcome = Some(outcome.1);
    }

    let rules = load_user_rules(state, user_ns).await?;
    let rule = rules
        .iter()
        .find(|r| r.id == rule_id)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("rule missing")))?;
    Ok((rule_to_public_json(rule), initial_outcome))
}

pub async fn delete_watch_rule(
    state: &AppState,
    user_ns: &str,
    rule_id: &str,
) -> Result<(), AppError> {
    let _guard = RULES_LOCK.lock().await;
    let mut rules = load_user_rules(state, user_ns).await?;
    rules.retain(|r| r.id != rule_id);
    save_user_rules(state, user_ns, &rules).await?;
    update_watch_index(state).await?;
    Ok(())
}

pub async fn update_watch_rule(
    state: &AppState,
    user_ns: &str,
    rule_id: &str,
    enabled: Option<bool>,
    interval_secs: Option<u64>,
) -> Result<Value, AppError> {
    let _guard = RULES_LOCK.lock().await;
    let mut rules = load_user_rules(state, user_ns).await?;
    let mut updated = None;
    for r in rules.iter_mut() {
        if r.id == rule_id {
            if let Some(e) = enabled {
                r.enabled = e;
                // Reset timer when toggled on so it doesn't immediately burst
                if e {
                    r.last_scan_at = Some(now_ts());
                }
            }
            if let Some(iv) = interval_secs {
                r.interval_secs = normalize_interval(iv);
            }
            updated = Some(r.clone());
            break;
        }
    }
    let Some(rule) = updated else {
        return Err(AppError::NotFound("自动导入目录不存在".to_string()));
    };
    save_user_rules(state, user_ns, &rules).await?;
    Ok(rule_to_public_json(&rule))
}

pub async fn scan_watch_rule_manual(
    state: &AppState,
    user_ns: &str,
    rule_id: &str,
) -> Result<(Value, ScanRunOutcome), AppError> {
    {
        let rules = load_user_rules(state, user_ns).await?;
        if !rules.iter().any(|r| r.id == rule_id) {
            return Err(AppError::NotFound("自动导入目录不存在".to_string()));
        }
    }
    match run_rule_scan(state, user_ns, rule_id, true, false).await {
        Ok((rule, outcome)) => Ok((rule_to_public_json(&rule), outcome)),
        Err(msg) => Err(AppError::BadRequest(msg)),
    }
}

async fn run_rule_scan(
    state: &AppState,
    user_ns: &str,
    rule_id: &str,
    manual: bool,
    baseline_only: bool,
) -> Result<(BookWatchRule, ScanRunOutcome), String> {
    let _running_guard = RunningGuard::try_acquire(rule_id)
        .ok_or_else(|| "该目录正在扫描中，请稍候再试".to_string())?;

    let rule_snapshot = {
        let rules = load_user_rules(state, user_ns)
            .await
            .map_err(|e| format!("读取规则失败：{e}"))?;
        rules
            .into_iter()
            .find(|r| r.id == rule_id)
            .ok_or_else(|| "自动导入目录已被删除".to_string())?
    };

    let rule_path = PathBuf::from(&rule_snapshot.path);
    let (collected, _capped) = match collect_book_files(
        &rule_path,
        rule_snapshot.recursive,
        MAX_DIR_IMPORT_FILES,
    ) {
        Ok(res) => res,
        Err(msg) => {
            let _guard = RULES_LOCK.lock().await;
            if let Ok(mut rules) = load_user_rules(state, user_ns).await {
                if let Some(r) = rules.iter_mut().find(|r| r.id == rule_id) {
                    r.last_scan_at = Some(now_ts());
                    r.last_error = msg.clone();
                    let _ = save_user_rules(state, user_ns, &rules).await;
                }
            }
            return Err(msg);
        }
    };

    let found_count = collected.len();
    let current_paths: HashSet<String> = collected
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    let now = now_ts();
    let mut pending: Vec<PathBuf> = Vec::new();
    let mut sig_by_path: HashMap<String, FileSig> = HashMap::new();

    for path in &collected {
        let meta = match tokio::fs::metadata(path).await {
            Ok(m) => m,
            Err(_) => continue,
        };
        let sig = file_sig(&meta);
        let pstr = path.to_string_lossy().to_string();
        sig_by_path.insert(pstr.clone(), sig);

        if baseline_only {
            continue;
        }
        if !manual && now - sig.mtime < STILL_WRITING_SECS {
            // File may still be uploading via SMB; pick it up on a later scan
            continue;
        }
        if rule_snapshot.imported_sigs.get(&pstr) == Some(&sig) {
            continue;
        }
        if !manual && rule_snapshot.failed_sigs.get(&pstr) == Some(&sig) {
            continue;
        }
        pending.push(path.clone());
    }

    let mut success_count = 0usize;
    let mut failed_all: Vec<FailedBookItem> = Vec::new();
    let mut ok_sigs: Vec<(String, FileSig)> = Vec::new();

    if baseline_only {
        ok_sigs = sig_by_path
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
    } else {
        for chunk in pending.chunks(25) {
            let (imported, failed) = import_local_book_files(state, user_ns, chunk).await;
            for (p, _book) in imported {
                let pstr = p.to_string_lossy().to_string();
                if let Some(sig) = sig_by_path.get(&pstr) {
                    ok_sigs.push((pstr, *sig));
                }
                success_count += 1;
            }
            failed_all.extend(failed);
        }
    }

    let fail_count = failed_all.len();
    let failed_sigs_to_mark: Vec<(String, FileSig)> = failed_all
        .iter()
        .filter_map(|f| {
            sig_by_path
                .get(&f.path)
                .map(|sig| (f.path.clone(), *sig))
        })
        .collect();

    let updated_rule = {
        let _guard = RULES_LOCK.lock().await;
        let mut rules = load_user_rules(state, user_ns)
            .await
            .map_err(|e| format!("保存扫描结果失败：{e}"))?;
        let mut found_rule = None;
        if let Some(r) = rules.iter_mut().find(|r| r.id == rule_id) {
            r.last_scan_at = Some(now);
            r.last_found = found_count as u32;
            r.last_new = if baseline_only { 0 } else { success_count as u32 };
            r.last_failed = if baseline_only { 0 } else { fail_count as u32 };
            r.last_error = String::new();
            r.last_failed_items = if baseline_only {
                Vec::new()
            } else {
                failed_all.iter().take(20).cloned().collect()
            };
            for (k, sig) in ok_sigs {
                r.imported_sigs.insert(k.clone(), sig);
                r.failed_sigs.remove(&k);
            }
            if !baseline_only {
                for (k, sig) in failed_sigs_to_mark {
                    r.failed_sigs.insert(k, sig);
                }
            }
            // Prune entries for files no longer in directory (or beyond cap)
            r.failed_sigs.retain(|k, _| current_paths.contains(k));
            if r.imported_sigs.len() > 50000 {
                r.imported_sigs.retain(|k, _| current_paths.contains(k));
            }
            found_rule = Some(r.clone());
        }
        if let Some(ref r) = found_rule {
            save_user_rules(state, user_ns, &rules)
                .await
                .map_err(|e| format!("保存规则失败：{e}"))?;
            Ok(r.clone())
        } else {
            Err("自动导入目录已被删除".to_string())
        }
    }?;

    Ok((
        updated_rule,
        ScanRunOutcome {
            found_count,
            success_count: if baseline_only { 0 } else { success_count },
            fail_count: if baseline_only { 0 } else { fail_count },
            failed: failed_all,
        },
    ))
}

fn uuid_like_id() -> String {
    use std::time::{SystemTime as ST, UNIX_EPOCH as UE};
    let nanos = ST::now()
        .duration_since(UE)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}{:x}", nanos, std::process::id())
}

pub fn spawn_background_scanner(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let index = state
                .json_document_service
                .read_list::<String>(APP_NAMESPACE, WATCH_INDEX_NAME)
                .await
                .unwrap_or_default();
            for user_ns in index {
                let rules = load_user_rules(&state, &user_ns).await.unwrap_or_default();
                for rule in rules {
                    if !rule.enabled || is_running(&rule.id) {
                        continue;
                    }
                    let due = match rule.last_scan_at {
                        Some(t) => now_ts() - t >= rule.interval_secs as i64,
                        None => true,
                    };
                    if due {
                        let st_clone = state.clone();
                        let uid = user_ns.clone();
                        let rid = rule.id.clone();
                        tokio::spawn(async move {
                            if let Err(e) = run_rule_scan(&st_clone, &uid, &rid, false, false).await {
                                tracing::warn!(rule_id = %rid, error = %e, "background book dir scan failed");
                            }
                        });
                    }
                }
            }
        }
    });
}
