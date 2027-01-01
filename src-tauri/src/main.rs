#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use config_core::{Engine, model::*};
use std::{path::PathBuf, sync::Mutex};
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

mod window;

struct Backend(Mutex<Option<Engine>>);

// 阻塞文件操作放入后台线程，不让解析 PowerShell 或磁盘同步冻结窗口。
async fn access<T, F>(app: tauri::AppHandle, action: F) -> std::result::Result<T, String>
where T: Send + 'static, F: FnOnce(&mut Engine) -> std::result::Result<T, String> + Send + 'static {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Backend>();
        let mut guard = state.inner().0.lock().map_err(|_| "后端状态锁异常，请关闭面板后重新打开。")?;
        // 初始化失败不缓存为永久错误，用户修复环境后可以从界面重试。
        if guard.is_none() { *guard = Some(Engine::open()?); }
        let engine = guard.as_mut().ok_or("后端初始化未完成。")?;
        action(engine)
    }).await.map_err(|error| format!("后端操作异常中断：{error}；如已开始写入，请使用恢复入口。"))?
}

#[tauri::command]
async fn bootstrap(app: tauri::AppHandle) -> std::result::Result<Bootstrap, String> {
    access(app, |engine| engine.bootstrap()).await
}

// 显式刷新可重试 macOS 命令注册，初次打开面板只读取配置。
#[tauri::command]
async fn refresh_inventory(app: tauri::AppHandle) -> std::result::Result<Bootstrap, String> {
    access(app, |engine| engine.refresh()).await
}

#[tauri::command]
async fn read_config(app: tauri::AppHandle, id: String) -> std::result::Result<Document, String> {
    access(app, move |engine| engine.read_config(&id)).await
}

#[tauri::command]
async fn preview_merge(
    app: tauri::AppHandle, kind: Kind, content: String, template: Option<String>, config_id: Option<String>,
    template_id: Option<String>, merge_priority: MergePriority, priority_overrides: Option<Vec<PriorityOverride>>,
    original_content: Option<String>,
) -> std::result::Result<MergePreview, String> {
    // 优先级作为显式预览参数传递，切换草稿时无需先写入绑定状态。
    access(app, move |engine| engine.preview_merge(kind, &content, template.as_deref(), config_id.as_deref(),
        template_id.as_deref(), merge_priority, priority_overrides.as_deref(), original_content.as_deref())).await
}

#[tauri::command]
async fn prepare_change(app: tauri::AppHandle, request: ChangeRequest) -> std::result::Result<Preparation, String> {
    access(app, move |engine| engine.prepare(request)).await
}

// 在获取引擎锁之前弹出系统对话框。前端只能发起选择，不能指定任意读写路径。
async fn choose_bundle(app: tauri::AppHandle, save: bool) -> Result<Option<PathBuf>> {
    tauri::async_runtime::spawn_blocking(move || {
        let window = app.get_webview_window("main").ok_or("无法定位面板窗口。")?;
        let dialog = app.dialog().file().set_parent(&window).add_filter("CLI Auto Panel", &["capbackup"]);
        let selected = if save {
            dialog.set_file_name("CLI-Auto-Panel.capbackup").blocking_save_file()
        } else { dialog.blocking_pick_file() };
        let Some(file) = selected else { return Ok(None) };
        // 系统对话框负责扩展名与覆盖确认，后端只使用用户实际选中的路径。
        let path = file.into_path().map_err(|e| format!("无法解析迁移包路径：{e}"))?;
        Ok(Some(path))
    }).await.map_err(|e| format!("选择迁移文件失败：{e}"))?
}

#[tauri::command]
async fn export_all(app: tauri::AppHandle, request: TransferRequest) -> Result<Option<String>> {
    let Some(path) = choose_bundle(app.clone(), true).await? else { return Ok(None) };
    access(app, move |engine| {
        engine.export_bundle(&path, request)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    }).await
}

#[tauri::command]
async fn prepare_import_all(app: tauri::AppHandle, request: TransferRequest) -> Result<Option<Preparation>> {
    let Some(path) = choose_bundle(app.clone(), false).await? else { return Ok(None) };
    access(app, move |engine| engine.prepare_import(&path, request).map(Some)).await
}

#[tauri::command]
async fn discard_preview(app: tauri::AppHandle, id: String) -> Result<()> {
    access(app, move |engine| {
        engine.discard_preview(&id);
        Ok(())
    }).await
}

#[tauri::command]
async fn update_layout(app: tauri::AppHandle, request: ChangeRequest) -> std::result::Result<LayoutOutcome, String> {
    access(app, move |engine| engine.update_layout(request)).await
}

#[tauri::command]
async fn commit_change(app: tauri::AppHandle, id: String) -> std::result::Result<CommitOutcome, String> {
    access(app, move |engine| engine.commit(&id)).await
}

#[tauri::command]
async fn recover_pending(app: tauri::AppHandle) -> std::result::Result<Bootstrap, String> {
    access(app, |engine| engine.recover()).await
}

fn main() {
    let application = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                // 已最小化的窗口仍标记为可见，先还原才能按原尺寸唤回并聚焦。
                if let Err(error) = window.unminimize() { eprintln!("无法还原已有面板窗口：{error}"); }
                if let Err(error) = window.show() { eprintln!("无法显示已有面板窗口：{error}"); }
                if let Err(error) = window.set_focus() { eprintln!("无法聚焦已有面板窗口：{error}"); }
            }
        }))
        // 恢复上次的正常窗口尺寸和最大化状态，启动位置交由系统决定。
        .plugin(
            tauri_plugin_window_state::Builder::default()
                // 由首次显示入口显式恢复一次，插件继续跟踪尺寸并在退出时保存。
                .with_state_flags(window::STATE_FLAGS)
                .skip_initial_state("main")
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            app.manage(Backend(Mutex::new(None)));
            window::show_initial(app)
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap, refresh_inventory, read_config, preview_merge, prepare_change,
            update_layout, commit_change, recover_pending, export_all, prepare_import_all, discard_preview
        ])
        .build(tauri::generate_context!());
    if let Err(error) = application.and_then(|app| {
        app.run(|_, _| {});
        Ok(())
    }) {
        // 启动失败时直接报告框架错误。
        eprintln!("面板启动失败：{error}");
        std::process::exit(1);
    }
}
