mod browser;
mod proxy;
mod tui;

use std::sync::Arc;
use tokio::sync::Mutex;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use browser::BrowserTokenProvider;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Mutex<Config>>,
    pub stats: Arc<Mutex<Stats>>,
    pub browser_provider: Option<BrowserTokenProvider>,
}

#[derive(Clone)]
pub struct Config {
    pub orchids_url: String,
    pub listen_port: u16,
    pub orchids_token: String,
    pub project_id: String,
    pub user_id: String,
}

#[derive(Clone, Default)]
pub struct Stats {
    pub total_requests: u64,
    pub active_requests: u64,
    pub total_tokens: u64,
    pub errors: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            orchids_url: std::env::var("ORCHIDS_URL")
                .unwrap_or_else(|_| "https://orchids-server.calmstone-6964e08a.westeurope.azurecontainerapps.io".to_string()),
            listen_port: std::env::var("LISTEN_PORT")
                .unwrap_or_else(|_| "8082".to_string())
                .parse()
                .unwrap_or(8082),
            orchids_token: std::env::var("ORCHIDS_TOKEN").unwrap_or_default(),
            project_id: std::env::var("ORCHIDS_PROJECT_ID").unwrap_or_default(),
            user_id: std::env::var("ORCHIDS_USER_ID").unwrap_or_default(),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| a == "--headless");
    let use_browser = args.iter().any(|a| a == "--browser" || a == "-b");

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(
            // 默认开启 debug 日志，方便排查问题
            std::env::var("RUST_LOG").unwrap_or_else(|_| "debug".into()),
        ))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let browser_provider = if use_browser {
        let provider = BrowserTokenProvider::new();
        provider.start()?;
        
        tracing::info!("Waiting for login (check browser window)...");
        let mut check_count = 0;
        
        // 不需要在这里阻塞等待完全成功，因为 browser_provider 现在支持持久化会话
        // 我们可以先尝试等待一小段时间，如果成功就打印，如果不成功也继续启动服务
        // 这样如果用户之前登录过，服务可以立即启动
        let max_wait = 30; // 等待 30 秒
        for _ in 0..max_wait {
            if let Some(token) = provider.get_token() {
                tracing::info!("Authentication detected! Token length: {}", token.len());
                
                if let Some(user_id) = provider.get_user_id() {
                    std::env::set_var("ORCHIDS_USER_ID", user_id.clone());
                    tracing::info!("Auto-configured user_id: {}", user_id);
                }
                
                if let Some(project_id) = provider.get_project_id() {
                    std::env::set_var("ORCHIDS_PROJECT_ID", project_id.clone());
                    tracing::info!("Auto-configured project_id: {}", project_id);
                }
                break;
            }
            tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        }
        
        Some(provider)
    } else {
        None
    };

    let state = AppState {
        config: Arc::new(Mutex::new(Config::default())),
        stats: Arc::new(Mutex::new(Stats::default())),
        browser_provider,
    };

    if headless || use_browser {
        proxy::run_server(state).await?;
    } else {
        tui::run_tui(state).await?;
    }

    Ok(())
}
