use crate::archive::{build_zip, unique_top_names, ZipSpec};
use crate::auth::SessionRole;
use crate::error::{ApiError, ApiResult};
use crate::fsops;
use crate::paths::{
    auto_rename, format_size, format_time, join_rel, resolve_existing, resolve_for_create,
    same_file, validate_name,
};
use crate::recycle;
use crate::server::{get_str, get_str_opt, json_value, shared};
use crate::state::SharedState;
use axum::body::Bytes;
use axum::extract::{Extension, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "项目".into())
}

fn ensure_not_root(root: &Path, target: &Path) -> Result<(), ApiError> {
    if target == root {
        return Err(ApiError::bad("不允许操作共享根目录"));
    }
    Ok(())
}

pub async fn mkdir(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let current = get_str_opt(&data, "current_path").unwrap_or_default();
    let name = get_str(&data, "name")?;
    let name = name.trim();
    validate_name(name).map_err(ApiError::bad)?;
    let root = state.root();
    let target = resolve_for_create(&root, &join_rel(&current, name))?;
    let target2 = target.clone();
    tokio::task::spawn_blocking(move || -> ApiResult<()> {
        if target2.exists() {
            return Err(ApiError::bad("目标位置已存在同名项目"));
        }
        std::fs::create_dir_all(&target2)
            .map_err(|e| ApiError::internal(format!("创建失败：{e}")))?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(format!("创建失败：{e}")))??;
    state.dir_sizes.invalidate_ancestors(&root, &target);
    state.log.line(&format!("创建文件夹：{}", name));
    Ok(Json(json!({ "success": true })))
}

pub async fn rename(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let src_rel = get_str(&data, "path")?;
    let new_name = get_str(&data, "new_name")?;
    let new_name = new_name.trim();
    validate_name(new_name).map_err(ApiError::bad)?;
    let root = state.root();
    let src = resolve_existing(&root, &src_rel)?;
    ensure_not_root(&root, &src)?;
    let dest = src.with_file_name(new_name);
    if dest.exists() && !same_file(&src, &dest) {
        return Err(ApiError::bad(format!(
            "重命名失败：目标位置已存在同名项目（{new_name}）"
        )));
    }
    if src == dest {
        return Ok(Json(json!({ "success": true })));
    }
    let src2 = src.clone();
    let dest2 = dest.clone();
    tokio::task::spawn_blocking(move || std::fs::rename(&src2, &dest2))
        .await
        .map_err(|e| ApiError::internal(format!("重命名失败：{e}")))?
        .map_err(|e| ApiError::bad(format!("重命名失败：{e}")))?;
    state.dir_sizes.invalidate_ancestors(&root, &src);
    state.dir_sizes.invalidate_ancestors(&root, &dest);
    state
        .log
        .line(&format!("重命名：{} → {}", name_of(&src), new_name));
    Ok(Json(json!({ "success": true })))
}

pub async fn move_one(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let src_rel = get_str(&data, "src")?;
    let dest_rel = get_str_opt(&data, "dest_dir").unwrap_or_default();
    let root = state.root();
    let src = resolve_existing(&root, &src_rel)?;
    ensure_not_root(&root, &src)?;
    let dest_dir = resolve_existing(&root, &dest_rel)?;
    if !dest_dir.is_dir() {
        return Err(ApiError::bad("目标不是文件夹"));
    }
    if src.is_dir() && dest_dir.starts_with(&src) {
        return Err(ApiError::bad(format!(
            "不能移动 [{}] 到其自身或子目录中",
            name_of(&src)
        )));
    }
    let target = dest_dir.join(name_of(&src));
    if target == src {
        return Err(ApiError::bad(format!(
            "[{}] 已在目标文件夹中",
            name_of(&src)
        )));
    }
    if target.exists() {
        return Err(ApiError::bad(format!(
            "移动失败：目标位置已存在同名项目（{}）",
            name_of(&target)
        )));
    }
    let src2 = src.clone();
    let target2 = target.clone();
    tokio::task::spawn_blocking(move || fsops::move_path(&src2, &target2))
        .await
        .map_err(|e| ApiError::internal(format!("移动失败：{e}")))?
        .map_err(|e| ApiError::bad(format!("移动失败：{e}")))?;
    state.dir_sizes.invalidate_ancestors(&root, &src);
    state.dir_sizes.invalidate_ancestors(&root, &target);
    state.log.line(&format!(
        "移动：{} → {}",
        name_of(&src),
        crate::paths::rel_string(&root, &dest_dir)
    ));
    Ok(Json(json!({ "success": true })))
}

fn collect_targets(
    root: &Path,
    srcs: &[String],
    dest_dir: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, ApiError> {
    if srcs.is_empty() {
        return Err(ApiError::bad("未选择任何项目"));
    }
    let mut out = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for rel in srcs {
        let src = resolve_existing(root, rel)?;
        ensure_not_root(root, &src)?;
        if src.is_dir() && dest_dir.starts_with(&src) {
            return Err(ApiError::bad(format!(
                "不能移动或复制 [{}] 到其自身或子目录中",
                name_of(&src)
            )));
        }
        let name = name_of(&src);
        let low = name.to_lowercase();
        if names.contains(&low) {
            return Err(ApiError::bad(format!("选中的项目存在同名冲突：{name}")));
        }
        names.push(low);
        let target = dest_dir.join(&name);
        if target == src {
            return Err(ApiError::bad(format!("[{name}] 已在目标文件夹中")));
        }
        if target.exists() {
            return Err(ApiError::bad(format!("目标位置已存在同名项目（{name}）")));
        }
        out.push((src, target));
    }
    Ok(out)
}

pub async fn move_many(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let dest_rel = get_str_opt(&data, "dest_dir").unwrap_or_default();
    let srcs: Vec<String> = data
        .get("srcs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let root = state.root();
    let dest_dir = resolve_existing(&root, &dest_rel)?;
    if !dest_dir.is_dir() {
        return Err(ApiError::bad("目标不是文件夹"));
    }
    let targets = collect_targets(&root, &srcs, &dest_dir)?;
    let Some(task) = state
        .tasks
        .try_create_heavy("move", format!("正在移动 {} 个项目 ...", targets.len()))
    else {
        return Err(ApiError::too_many("当前后台任务过多，请稍后重试"));
    };
    let state_t = state.clone();
    let task_t = task.clone();
    let root_t = root.clone();
    tokio::task::spawn_blocking(move || {
        let total: u64 = targets
            .iter()
            .map(|(src, _)| fsops::prewalk_bytes(src).1)
            .sum();
        task_t.set_total(total);
        let mut ok = 0;
        let mut fails = Vec::new();
        for (src, dst) in &targets {
            if task_t.is_cancelled() {
                break;
            }
            match fsops::move_any(src, dst, &task_t) {
                Ok(_) => {
                    ok += 1;
                    state_t.dir_sizes.invalidate_ancestors(&root_t, src);
                    state_t.dir_sizes.invalidate_ancestors(&root_t, dst);
                    state_t.log.line(&format!("移动：{} 完成", name_of(src)));
                }
                Err(err) => {
                    if task_t.is_cancelled() {
                        remove_partial(dst);
                        break;
                    }
                    fails.push(format!("{}：{err}", name_of(src)));
                }
            }
        }
        if task_t.is_cancelled() {
            task_t.finish_cancelled("移动已取消");
            return;
        }
        let message = if fails.is_empty() {
            format!("移动完成：共 {ok} 个")
        } else {
            format!(
                "移动完成：成功 {ok} 个，失败 {} 个（{}）",
                fails.len(),
                fails.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            )
        };
        if ok == 0 && !fails.is_empty() {
            task_t.finish_failed(message);
        } else {
            task_t.finish_done(message, None);
        }
    });
    Ok(Json(json!({ "success": true, "task_id": task.id })))
}

pub async fn copy(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let src_rel = get_str(&data, "src")?;
    let dest_rel = get_str_opt(&data, "dest_dir").unwrap_or_default();
    let root = state.root();
    let src = resolve_existing(&root, &src_rel)?;
    ensure_not_root(&root, &src)?;
    let dest_dir = resolve_existing(&root, &dest_rel)?;
    if !dest_dir.is_dir() {
        return Err(ApiError::bad("目标不是文件夹"));
    }
    if src.is_dir() && dest_dir.starts_with(&src) {
        return Err(ApiError::bad(format!(
            "不能复制 [{}] 到其自身或子目录中",
            name_of(&src)
        )));
    }
    let target = dest_dir.join(name_of(&src));
    if target == src {
        return Err(ApiError::bad(format!(
            "[{}] 已在目标文件夹中",
            name_of(&src)
        )));
    }
    if target.exists() {
        return Err(ApiError::bad(format!(
            "目标位置已存在同名项目（{}）",
            name_of(&target)
        )));
    }
    let Some(task) = state
        .tasks
        .try_create_heavy("copy", format!("正在复制 {} ...", name_of(&src)))
    else {
        return Err(ApiError::too_many("当前后台任务过多，请稍后重试"));
    };
    let state_t = state.clone();
    let task_t = task.clone();
    let src2 = src.clone();
    let target2 = target.clone();
    let root_t = root.clone();
    tokio::task::spawn_blocking(move || {
        let (_, total) = fsops::prewalk_bytes(&src2);
        task_t.set_total(total);
        match fsops::copy_any(&src2, &target2, &task_t) {
            Ok(_) => {
                state_t.dir_sizes.invalidate_ancestors(&root_t, &target2);
                state_t.log.line(&format!("复制：{} 完成", name_of(&src2)));
                task_t.finish_done("复制完成", None);
            }
            Err(err) => {
                remove_partial(&target2);
                if task_t.is_cancelled() {
                    task_t.finish_cancelled("复制已取消");
                } else {
                    task_t.finish_failed(format!("复制失败：{err}"));
                }
            }
        }
    });
    Ok(Json(json!({ "success": true, "task_id": task.id })))
}

fn remove_partial(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.is_dir() {
            let _ = std::fs::remove_dir_all(path);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub async fn copy_many(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let dest_rel = get_str_opt(&data, "dest_dir").unwrap_or_default();
    let srcs: Vec<String> = data
        .get("srcs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let root = state.root();
    let dest_dir = resolve_existing(&root, &dest_rel)?;
    if !dest_dir.is_dir() {
        return Err(ApiError::bad("目标不是文件夹"));
    }
    let targets = collect_targets(&root, &srcs, &dest_dir)?;
    let Some(task) = state
        .tasks
        .try_create_heavy("copy", format!("正在复制 {} 个项目 ...", targets.len()))
    else {
        return Err(ApiError::too_many("当前后台任务过多，请稍后重试"));
    };
    let state_t = state.clone();
    let task_t = task.clone();
    let root_t = root.clone();
    tokio::task::spawn_blocking(move || {
        let total: u64 = targets
            .iter()
            .map(|(src, _)| fsops::prewalk_bytes(src).1)
            .sum();
        task_t.set_total(total);
        let mut ok = 0;
        let mut fails = Vec::new();
        for (src, dst) in &targets {
            if task_t.is_cancelled() {
                break;
            }
            match fsops::copy_any(src, dst, &task_t) {
                Ok(_) => {
                    ok += 1;
                    state_t.dir_sizes.invalidate_ancestors(&root_t, dst);
                    state_t.log.line(&format!("复制：{} 完成", name_of(src)));
                }
                Err(err) => {
                    remove_partial(dst);
                    if task_t.is_cancelled() {
                        break;
                    }
                    fails.push(format!("{}：{err}", name_of(src)));
                }
            }
        }
        if task_t.is_cancelled() {
            task_t.finish_cancelled("复制已取消");
            return;
        }
        let message = if fails.is_empty() {
            format!("复制完成：共 {ok} 个")
        } else {
            format!(
                "复制完成：成功 {ok} 个，失败 {} 个（{}）",
                fails.len(),
                fails.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            )
        };
        if ok == 0 && !fails.is_empty() {
            task_t.finish_failed(message);
        } else {
            task_t.finish_done(message, None);
        }
    });
    Ok(Json(json!({ "success": true, "task_id": task.id })))
}

pub async fn delete(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let rel = get_str(&data, "path")?;
    let root = state.root();
    let src = resolve_existing(&root, &rel)?;
    ensure_not_root(&root, &src)?;
    let task = state
        .tasks
        .create("delete", format!("正在删除 {} ...", name_of(&src)));
    let state_t = state.clone();
    let task_t = task.clone();
    let rel2 = rel.clone();
    let root_t = root.clone();
    tokio::task::spawn_blocking(move || match recycle::move_to_recycle(&state_t, &src) {
        Ok(_) => {
            state_t.dir_sizes.invalidate_ancestors(&root_t, &src);
            state_t.log.line(&format!("已移入回收站：{rel2}"));
            task_t.finish_done("删除完成（已移入回收站）", None);
        }
        Err(err) => task_t.finish_failed(format!("删除失败：{err}")),
    });
    Ok(Json(json!({ "success": true, "task_id": task.id })))
}

pub async fn delete_many(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let paths: Vec<String> = data
        .get("paths")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return Err(ApiError::bad("未选择任何项目"));
    }
    let root = state.root();
    let mut targets = Vec::new();
    for rel in &paths {
        let path = resolve_existing(&root, rel)?;
        ensure_not_root(&root, &path)?;
        targets.push(path);
    }
    let task = state
        .tasks
        .create("delete", format!("正在删除 {} 个项目 ...", targets.len()));
    let state_t = state.clone();
    let task_t = task.clone();
    let root_t = root.clone();
    tokio::task::spawn_blocking(move || {
        task_t.set_total(targets.len() as u64);
        let mut ok = 0;
        let mut fails = Vec::new();
        for target in &targets {
            match recycle::move_to_recycle(&state_t, target) {
                Ok(_) => {
                    ok += 1;
                    state_t.dir_sizes.invalidate_ancestors(&root_t, target);
                    state_t
                        .log
                        .line(&format!("已移入回收站：{}", name_of(target)));
                }
                Err(err) => fails.push(format!("{}：{err}", name_of(target))),
            }
            task_t.add_done(1);
        }
        let message = if fails.is_empty() {
            format!("删除完成：共 {ok} 个（已移入回收站）")
        } else {
            format!("删除完成：成功 {ok} 个，失败 {} 个", fails.len())
        };
        if ok == 0 && !fails.is_empty() {
            task_t.finish_failed(message);
        } else {
            task_t.finish_done(message, None);
        }
    });
    Ok(Json(json!({ "success": true, "task_id": task.id })))
}

pub async fn check_conflicts(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let current = get_str_opt(&data, "current_path").unwrap_or_default();
    let rels: Vec<String> = data
        .get("rel_paths")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let root = state.root();
    let conflicts = tokio::task::spawn_blocking(move || -> ApiResult<Vec<String>> {
        let mut conflicts = Vec::new();
        for rel in rels {
            let target = resolve_for_create(&root, &join_rel(&current, &rel))?;
            if target.exists() {
                conflicts.push(rel);
            }
        }
        Ok(conflicts)
    })
    .await
    .map_err(|e| ApiError::internal(format!("检查同名冲突失败：{e}")))??;
    Ok(Json(json!({ "success": true, "conflicts": conflicts })))
}

pub async fn mkfile(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    const MAX_NEW_BYTES: usize = 1024 * 1024;
    let state = shared(state);
    let data = json_value(&body)?;
    let current = get_str_opt(&data, "current_path").unwrap_or_default();
    let name = get_str(&data, "name")?;
    let name = name.trim();
    validate_name(name).map_err(ApiError::bad)?;
    let content = get_str_opt(&data, "content").unwrap_or_default();
    if content.len() > MAX_NEW_BYTES {
        return Err(ApiError::too_large("新建文件内容不能超过 1 MB"));
    }
    let root = state.root();
    let rel_target = join_rel(&current, name);
    let target = resolve_for_create(&root, &rel_target)?;
    if target == root {
        return Err(ApiError::bad("不允许在共享根目录创建文件"));
    }
    let target2 = target.clone();
    let bytes = content.into_bytes();
    let len = bytes.len();
    tokio::task::spawn_blocking(move || -> ApiResult<()> {
        if target2.exists() {
            return Err(ApiError::bad("目标位置已存在同名项目"));
        }
        if let Some(parent) = target2.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ApiError::internal(format!("创建目录失败：{e}")))?;
        }
        std::fs::write(&target2, &bytes)
            .map_err(|e| ApiError::internal(format!("创建文件失败：{e}")))?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(format!("创建文件失败：{e}")))??;
    state.dir_sizes.invalidate_ancestors(&root, &target);
    state
        .log
        .line(&format!("新建文件：{rel_target}（{len} 字节）"));
    Ok(Json(json!({
        "success": true,
        "rel_path": crate::paths::rel_string(&root, &target),
        "name": name,
    })))
}

#[derive(Deserialize, Default)]
pub struct StatQuery {
    path: Option<String>,
    hash: Option<String>,
}

pub async fn stat(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    Query(query): Query<StatQuery>,
) -> ApiResult<Json<Value>> {
    const MAX_HASH_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    let state = shared(state);
    let rel = query
        .path
        .unwrap_or_default()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let want_hash = matches!(query.hash.as_deref(), Some("1") | Some("true"));
    let root = state.effective_root(role.is_guest())?;
    let path = resolve_existing(&root, &rel)?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError::not_found("目标不存在"))?;
    let is_dir = meta.is_dir();
    let name = if path == root {
        "根目录".to_string()
    } else {
        name_of(&path)
    };
    let mtime = meta.modified().map(format_time).unwrap_or_default();
    let mime = if is_dir {
        "inode/directory".to_string()
    } else {
        mime_guess::from_path(&path)
            .first_or_octet_stream()
            .essence_str()
            .to_string()
    };

    if is_dir {
        let state2 = state.clone();
        let path2 = path.clone();
        let (file_count, total_size) =
            tokio::task::spawn_blocking(move || state2.dir_sizes.get(&path2))
                .await
                .unwrap_or((0, 0));
        return Ok(Json(json!({
            "success": true,
            "name": name,
            "rel_path": rel,
            "is_dir": true,
            "size_bytes": total_size,
            "size": format_size(total_size),
            "dir_files": file_count,
            "mtime": mtime,
            "mime": mime,
            "sha256": Value::Null,
        })));
    }

    let size_bytes = meta.len();
    let sha256 = if want_hash {
        if size_bytes > MAX_HASH_BYTES {
            return Err(ApiError::too_large("文件超过 2 GB，暂不支持在线计算哈希"));
        }
        let path2 = path.clone();
        let digest = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let mut file =
                std::fs::File::open(&path2).map_err(|e| format!("无法打开文件：{e}"))?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| format!("读取文件失败：{e}"))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let sum = hasher.finalize();
            let mut hex = String::with_capacity(64);
            for b in sum {
                use std::fmt::Write;
                let _ = write!(hex, "{b:02x}");
            }
            Ok(hex)
        })
        .await
        .map_err(|e| ApiError::internal(format!("计算哈希失败：{e}")))?
        .map_err(ApiError::internal)?;
        Some(digest)
    } else {
        None
    };

    Ok(Json(json!({
        "success": true,
        "name": name,
        "rel_path": rel,
        "is_dir": false,
        "size_bytes": size_bytes,
        "size": format_size(size_bytes),
        "dir_files": Value::Null,
        "mtime": mtime,
        "mime": mime,
        "sha256": sha256,
    })))
}

pub async fn zip_create(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let current = get_str_opt(&data, "current_path").unwrap_or_default();
    let paths: Vec<String> = data
        .get("paths")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return Err(ApiError::bad("未选择任何项目"));
    }
    let root = state.root();
    let dest_dir = resolve_existing(&root, &current)?;
    if !dest_dir.is_dir() {
        return Err(ApiError::bad("当前目录不存在"));
    }
    let mut sources = Vec::new();
    for rel in &paths {
        let p = resolve_existing(&root, rel)?;
        ensure_not_root(&root, &p)?;
        sources.push(p);
    }
    let raw_name = get_str_opt(&data, "name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if sources.len() == 1 {
                format!("{}.zip", name_of(&sources[0]))
            } else {
                format!(
                    "压缩包_{}.zip",
                    chrono::Local::now().format("%Y%m%d_%H%M%S")
                )
            }
        });
    let final_name = if raw_name.to_ascii_lowercase().ends_with(".zip") {
        raw_name
    } else {
        format!("{raw_name}.zip")
    };
    validate_name(&final_name).map_err(ApiError::bad)?;
    let target = auto_rename(&dest_dir.join(&final_name));
    let target_name = name_of(&target);
    let named = unique_top_names(&sources);
    let specs: Vec<ZipSpec> = named
        .into_iter()
        .map(|(path, prefix)| ZipSpec { path, prefix })
        .collect();
    let Some(task) = state
        .tasks
        .try_create_heavy("zip", format!("正在压缩为 {target_name} ..."))
    else {
        return Err(ApiError::too_many("当前后台任务过多，请稍后重试"));
    };
    let task_id = task.id.clone();
    let task_t = task.clone();
    let state_t = state.clone();
    let root_t = root.clone();
    let target_name_t = target_name.clone();
    let tmp_zip = target.with_file_name(format!(".nb_zip_{}.tmp", task_t.id));
    tokio::task::spawn_blocking(move || {
        let compress = state_t.cfg().zip_compress;
        match build_zip(&specs, &tmp_zip, compress, &task_t) {
            Ok(size) => {
                if let Err(err) = std::fs::rename(&tmp_zip, &target) {
                    let _ = std::fs::remove_file(&tmp_zip);
                    task_t.finish_failed(format!("保存压缩包失败：{err}"));
                    return;
                }
                state_t.dir_sizes.invalidate_ancestors(&root_t, &target);
                state_t.log.line(&format!(
                    "在线压缩完成：{target_name_t}（{}）",
                    format_size(size)
                ));
                task_t.finish_done(format!("已压缩为 {target_name_t}"), None);
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_zip);
                if task_t.is_cancelled() {
                    task_t.finish_cancelled("压缩已取消");
                } else {
                    task_t.finish_failed(format!("压缩失败：{err}"));
                }
            }
        }
    });
    Ok(Json(json!({ "success": true, "task_id": task_id, "name": target_name })))
}
