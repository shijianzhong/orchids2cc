use headless_chrome::{Browser, LaunchOptions};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ORCHIDS_URL: &str = "https://orchids.app";

#[derive(Clone)]
pub struct BrowserTokenProvider {
    token: Arc<Mutex<Option<String>>>,
    user_id: Arc<Mutex<Option<String>>>,
    project_id: Arc<Mutex<Option<String>>>,
}

impl BrowserTokenProvider {
    pub fn new() -> Self {
        Self {
            token: Arc::new(Mutex::new(None)),
            // Hardcoded values as requested for debugging
            user_id: Arc::new(Mutex::new(Some("".to_string()))),
            project_id: Arc::new(Mutex::new(Some("".to_string()))),
        }
    }

    pub fn get_token(&self) -> Option<String> {
        self.token.lock().unwrap().clone()
    }

    pub fn get_user_id(&self) -> Option<String> {
        self.user_id.lock().unwrap().clone()
    }

    pub fn get_project_id(&self) -> Option<String> {
        self.project_id.lock().unwrap().clone()
    }

    pub fn start(&self) -> Result<(), Box<dyn std::error::Error>> {
        let token_clone = self.token.clone();
        let user_id_clone = self.user_id.clone();
        let project_id_clone = self.project_id.clone();

        std::thread::spawn(move || {
            if let Err(e) = run_browser(token_clone, user_id_clone, project_id_clone) {
                tracing::error!("Browser error: {}", e);
            }
        });

        Ok(())
    }
}

fn run_browser(
    token: Arc<Mutex<Option<String>>>,
    user_id: Arc<Mutex<Option<String>>>,
    project_id: Arc<Mutex<Option<String>>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing::info!("Launching browser...");

    // 计算用户数据目录，用于持久化登录状态
    let user_data_dir = if let Ok(home) = std::env::var("HOME") {
        let path = std::path::PathBuf::from(home).join(".orchids2cc").join("chrome_data");
        tracing::info!("Using Chrome user data dir: {:?}", path);
        Some(path)
    } else {
        tracing::warn!("Could not find HOME directory, browser session will not be persisted");
        None
    };

    let options = LaunchOptions {
        headless: false,
        sandbox: true,
        // 禁用空闲超时，让浏览器保持运行
        idle_browser_timeout: Duration::MAX, 
        path: Some(std::path::PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")),
        user_data_dir,
        ..Default::default()
    };

    let browser = Browser::new(options)?;
    let tab = browser.new_tab()?;

    tab.set_default_timeout(Duration::from_secs(120));
    tab.navigate_to(ORCHIDS_URL)?;
    // tab.wait_until_navigated()?; // 移除强制等待，因为持久化登录可能直接进入

    tracing::info!("Browser opened. Please log in to Orchids in the browser window.");
    tracing::info!("Waiting for authentication...");

    // 移除超时限制，支持长时间运行
    // let start = std::time::Instant::now();
    // let timeout = Duration::from_secs(300);

    let mut logged_in = false;
    
    loop {
        // if start.elapsed() > timeout { ... } // 移除超时检查

        match tab.get_cookies() {
            Ok(cookies) => {
                if !logged_in && !cookies.is_empty() {
                    let cookie_names: Vec<_> = cookies.iter().map(|c| c.name.as_str()).collect();
                    tracing::debug!("Available cookies: {:?}", cookie_names);
                }
                
                if let Some(session_cookie) = cookies.iter().find(|c| c.name == "__session") {
                    if !logged_in {
                        tracing::info!("Found Clerk __session cookie!");
                        tracing::info!("Authentication successful!");
                        logged_in = true;

                        // 更新 Token
                        {
                            let mut t = token.lock().unwrap();
                            *t = Some(session_cookie.value.clone());
                        }

                        // 尝试获取 user_id 和 project_id (仅首次登录成功时尝试)
                        match extract_user_info(&tab, user_id.clone(), project_id.clone()) {
                            Ok(_) => {
                                tracing::info!("User information extracted successfully!");
                            }
                            Err(e) => {
                                tracing::warn!("Failed to extract user info: {}", e);
                            }
                        }
                    } else {
                        // 持续更新 Token (以防轮换)
                        let mut t = token.lock().unwrap();
                        if t.as_ref() != Some(&session_cookie.value) {
                            tracing::info!("Session token refreshed!");
                            *t = Some(session_cookie.value.clone());
                        }
                    }
                } else {
                    // 如果曾经登录过，但现在没有 session cookie 了
                    if logged_in {
                        tracing::warn!("Session lost! Waiting for re-authentication...");
                        logged_in = false;
                        {
                            let mut t = token.lock().unwrap();
                            *t = None;
                        }
                    }
                }
            },
            Err(e) => {
                tracing::debug!("Error getting cookies (browser might be closed?): {}", e);
                // 如果浏览器关闭了，这里可能会一直报错。
                // 简单的做法是继续重试，复杂的做法是尝试重启浏览器。
                // 暂时保持重试。
            }
        }

        std::thread::sleep(Duration::from_secs(5));
    }
}

fn extract_user_info(
    tab: &headless_chrome::Tab,
    user_id: Arc<Mutex<Option<String>>>,
    project_id: Arc<Mutex<Option<String>>>,
) -> Result<(), Box<dyn std::error::Error>> {
    tracing::info!("Extracting user information...");

    // Check if we have hardcoded values
    {
        let uid = user_id.lock().unwrap();
        let pid = project_id.lock().unwrap();
        if uid.is_some() && pid.is_some() {
            tracing::info!("Using hardcoded/pre-set User ID ({}) and Project ID. Skipping extraction.", uid.as_ref().unwrap());
            return Ok(());
        }
    }
    
    // 等待页面完全加载，多次重试
    let mut retries = 0;
    let max_retries = 10;
    
    while retries < max_retries {
        std::thread::sleep(Duration::from_secs(2));
        retries += 1;
        tracing::debug!("Attempt {} to extract user info", retries);
        
        // 尝试从localStorage获取用户信息
        let user_info_script = r#"
            (function() {
                try {
                    // 1. 尝试从 project-storage 获取 (Orchids 新版)
                    const projectStorage = localStorage.getItem('project-storage');
                    let projectStorageDebug = "";
                    if (projectStorage) {
                        try {
                            const data = JSON.parse(projectStorage);
                            const uid = data.userId || data.state?.userId;
                            if (uid) return String(uid);
                            
                            // 记录调试信息：project-storage 的键结构
                            projectStorageDebug = "PS_KEYS:[" + Object.keys(data).join(',') + "]";
                            if (data.state) {
                                projectStorageDebug += " PS_STATE_KEYS:[" + Object.keys(data.state).join(',') + "]";
                            }
                        } catch(e) {
                            projectStorageDebug = "PS_ERROR:" + e.toString();
                        }
                    }

                    // 2. 尝试从 clerk 获取
                    const clerkData = localStorage.getItem('clerk_user');
                    if (clerkData) {
                         try {
                            const user = JSON.parse(clerkData);
                            const userId = user.id || user.publicMetadata?.userId || user.userId;
                            if (userId) return String(userId);
                         } catch(e) {}
                    }
                    
                    // 3. 遍历查找 localStorage
                    const keys = Object.keys(localStorage);
                    for (const key of keys) {
                        if (key.includes('user') || key.includes('clerk')) {
                            try {
                                const value = localStorage.getItem(key);
                                const parsed = JSON.parse(value);
                                if (parsed.id && String(parsed.id).startsWith('user_')) {
                                    return String(parsed.id);
                                }
                            } catch(e) {}
                        }
                    }

                    // 4. 尝试 sessionStorage
                    try {
                        const sessionKeys = Object.keys(sessionStorage);
                        for (const key of sessionKeys) {
                            if (key.includes('user') || key.includes('clerk')) {
                                try {
                                    const value = sessionStorage.getItem(key);
                                    const parsed = JSON.parse(value);
                                    if (parsed.id && String(parsed.id).startsWith('user_')) {
                                        return String(parsed.id);
                                    }
                                } catch(e) {}
                            }
                        }
                    } catch(e) {}
                    
                    // 如果没找到，返回调试信息
                    return "DEBUG_KEYS:" + keys.join(',') + " " + projectStorageDebug;
                } catch(e) {
                    return "ERROR:" + e.toString();
                }
            })()
        "#;
        
        if let Ok(result) = tab.evaluate(user_info_script, false) {
            if let Some(value) = &result.value {
                if let Some(result_str) = value.as_str() {
                    if result_str.starts_with("DEBUG_KEYS:") {
                        tracing::warn!("User ID not found yet. Available keys: {}", &result_str[11..]);
                    } else if result_str.starts_with("ERROR:") {
                        tracing::error!("Script error: {}", &result_str[6..]);
                    } else if !result_str.is_empty() {
                        tracing::info!("Found user_id: {}", result_str);
                        let mut uid = user_id.lock().unwrap();
                        *uid = Some(result_str.to_string());
                        break;
                    }
                }
            } else {
                tracing::warn!("User info script returned None/Null");
            }
        } else {
            tracing::error!("Failed to evaluate user info script");
        }
    }
    
    // 检查是否成功获取了 user_id
    let uid = user_id.lock().unwrap();
    if uid.is_none() {
        tracing::warn!("Failed to extract user_id after {} attempts", max_retries);
        tracing::warn!("This might be because:");
        tracing::warn!("  1. User is not logged in yet");
        tracing::warn!("  2. Page is still loading");
        tracing::warn!("  3. User data structure has changed");
        return Err("Failed to extract user_id".into());
    }
    
    // 尝试获取或创建项目
    let project_script = r#"
        (async function() {
            try {
                // 1. 尝试从 project-storage 获取当前项目
                const projectStorage = localStorage.getItem('project-storage');
                if (projectStorage) {
                    try {
                        const data = JSON.parse(projectStorage);
                        // 检查 data.currentProject.id 或 data.state.currentProject.id
                        const currentProject = data.currentProject || data.state?.currentProject;
                        if (currentProject && currentProject.id) {
                            console.log('Found project ID in project-storage:', currentProject.id);
                            return currentProject.id;
                        }
                    } catch(e) {
                        console.error('Failed to parse project-storage for project:', e);
                    }
                }

                // 2. 尝试获取现有项目 (API)
                const projectsResponse = await fetch('/api/projects', {
                    method: 'GET',
                    headers: {
                        'Content-Type': 'application/json',
                    }
                });
                
                if (projectsResponse.ok) {
                    const projects = await projectsResponse.json();
                    if (projects && projects.length > 0) {
                        return projects[0].id;
                    }
                }
                
                // 如果没有项目，创建一个新项目
                const createResponse = await fetch('/api/projects/create', {
                    method: 'POST',
                    headers: {
                        'Content-Type': 'application/json',
                    },
                    body: JSON.stringify({
                        name: 'Orchids2CC Project'
                    })
                });
                
                if (createResponse.ok) {
                    const project = await createResponse.json();
                    return project.id;
                }
                
                return null;
            } catch(e) {
                console.error('Failed to get project info:', e);
                return null;
            }
        })()
    "#;
    
    if let Ok(result) = tab.evaluate(project_script, true) {
        if let Some(value) = &result.value {
            if let Some(project_id_str) = value.as_str() {
                if !project_id_str.is_empty() {
                    tracing::info!("Found/created project_id: {}", project_id_str);
                    let mut pid = project_id.lock().unwrap();
                    *pid = Some(project_id_str.to_string());
                }
            }
        }
    }
    
    Ok(())
}
