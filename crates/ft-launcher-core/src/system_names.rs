//! Alternate lookup names for Windows apps, identified by target independently of locale.
use crate::catalog::RawTarget;
use crate::pathkey::{file_name, PathKey};

const SETTINGS: &str = "windows.immersivecontrolpanel";

fn family(app_id: &str) -> &str {
    app_id.split(['_', '!']).next().unwrap_or_default()
}

const CALCULATOR: &[&str] = &["Calculator", "计算器", "計算器", "計算機", "小算盤"];
const NOTEPAD: &[&str] = &["Notepad", "记事本", "記事本"];
const PAINT: &[&str] = &["Paint", "MSPaint", "画图", "畫圖", "小畫家"];
const SNIPPING: &[&str] = &["Snipping Tool", "截图工具", "截圖工具", "剪取工具"];

pub(crate) fn synonyms(target: &RawTarget) -> &'static [&'static str] {
    match target {
        RawTarget::Packaged { app_id } => match family(app_id).to_ascii_lowercase().as_str() {
            SETTINGS => &["Settings", "System Settings", "设置", "系统设置", "設定", "系統設定", "設置", "系統設置"],
            "microsoft.windowscalculator" => CALCULATOR,
            "microsoft.windowsnotepad" => NOTEPAD,
            "microsoft.paint" => PAINT,
            "microsoft.screensketch" => SNIPPING,
            "microsoft.windowsterminal" => &["Terminal", "Windows Terminal", "终端", "終端", "終端機"],
            "microsoft.windowsstore" => &["Microsoft Store", "应用商店", "應用商店", "商店"],
            "microsoft.windowscamera" => &["Camera", "相机", "相機"],
            "microsoft.windowsalarms" => &["Clock", "Alarms & Clock", "时钟", "時鐘", "闹钟", "鬧鐘"],
            "microsoft.windows.photos" => &["Photos", "照片", "相片"],
            "microsoft.bingweather" => &["Weather", "天气", "天氣"],
            "microsoft.windowssoundrecorder" => &["Sound Recorder", "录音机", "錄音機"],
            "microsoft.microsoftstickynotes" => &["Sticky Notes", "便笺", "便箋", "自黏便箋"],
            "microsoft.yourphone" => &["Phone Link", "手机连接", "手機連結"],
            "microsoft.todos" => &["To Do", "待办", "待辦"],
            "microsoft.windowscommunicationsapps" | "microsoft.outlookforwindows" => &["Mail", "邮件", "郵件"],
            _ => &[],
        },
        RawTarget::File { path, .. } => {
            let key = PathKey::from_windows_path(path);
            if !key.as_str().contains(r"\WINDOWS\") {
                return &[];
            }
            match file_name(key.as_str()).to_ascii_lowercase().as_str() {
                "explorer.exe" => &["File Explorer", "Explorer", "文件资源管理器", "资源管理器", "檔案總管"],
                "control.exe" => &["Control Panel", "控制面板", "控制台"],
                "taskmgr.exe" => &["Task Manager", "任务管理器", "工作管理員"],
                "cmd.exe" => &["Command Prompt", "cmd", "命令提示符", "命令提示字元"],
                "notepad.exe" => NOTEPAD,
                "calc.exe" => CALCULATOR,
                "mspaint.exe" => PAINT,
                "regedit.exe" => &["Registry Editor", "regedit", "注册表编辑器", "登錄編輯程式"],
                "mstsc.exe" => &["Remote Desktop Connection", "mstsc", "远程桌面连接", "遠端桌面連線"],
                "snippingtool.exe" => SNIPPING,
                "magnify.exe" => &["Magnifier", "放大镜", "放大鏡"],
                "osk.exe" => &["On-Screen Keyboard", "屏幕键盘", "螢幕小鍵盤"],
                "charmap.exe" => &["Character Map", "字符映射表", "字元對應表"],
                "msconfig.exe" => &["System Configuration", "系统配置", "系統設定"],
                "perfmon.exe" => &["Performance Monitor", "性能监视器", "效能監視器"],
                "resmon.exe" => &["Resource Monitor", "资源监视器", "資源監視器"],
                "powershell.exe" => &["Windows PowerShell", "PowerShell", "终端", "終端機"],
                "eventvwr.msc" => &["Event Viewer", "事件查看器", "事件檢視器"],
                "services.msc" => &["Services", "服务", "服務"],
                "devmgmt.msc" => &["Device Manager", "设备管理器", "裝置管理員"],
                "diskmgmt.msc" => &["Disk Management", "磁盘管理", "磁碟管理"],
                _ => &[],
            }
        }
        RawTarget::Url { .. } => &[],
    }
}
