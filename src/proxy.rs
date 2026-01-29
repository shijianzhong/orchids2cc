use crate::AppState;
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, post},
    Router,
};
use bytes::Bytes;
use futures::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::convert::Infallible;
use std::io::Write;
use tokio_stream::wrappers::ReceiverStream;
use tower_http::cors::{Any, CorsLayer};

const ORCHIDS_API_URL: &str = "https://orchids-server.calmstone-6964e08a.westeurope.azurecontainerapps.io/agent/coding-agent";

pub async fn run_server(state: AppState) -> Result<(), Box<dyn std::error::Error>> {
    let port = state.config.lock().await.listen_port;

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/v1/messages", post(handle_messages))
        .route("/v1/messages", any(handle_options))
        .route("/api/v1/messages", post(handle_messages))
        .route("/api/v1/messages", any(handle_options))
        .route("/health", any(health_check))
        .layer(cors)
        .with_state(state);

    let addr = format!("0.0.0.0:{}", port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("========================================");
    tracing::info!("Proxy server started successfully!");
    tracing::info!("Listening on: http://{}", addr);
    tracing::info!("Local access: http://127.0.0.1:{}", port);
    tracing::info!("========================================");
    axum::serve(listener, app).await?;

    Ok(())
}

async fn health_check() -> impl IntoResponse {
    (StatusCode::OK, "OK")
}

async fn handle_options() -> impl IntoResponse {
    StatusCode::OK
}

#[derive(Deserialize)]
struct ClaudeRequest {
    model: Option<String>,
    messages: Vec<ClaudeMessage>,
    max_tokens: Option<u32>,
    stream: Option<bool>,
    system: Option<Value>,
}

#[derive(Deserialize, Clone)]
struct ClaudeMessage {
    role: String,
    content: Value,
}

#[derive(Serialize)]
struct OrchidsRequest {
    prompt: String,
    #[serde(rename = "chatHistory")]
    chat_history: Vec<OrchidsChatMessage>,
    #[serde(rename = "projectId")]
    project_id: String,
    #[serde(rename = "currentPage")]
    current_page: Option<OrchidsCurrentPage>,
    #[serde(rename = "agentMode")]
    agent_mode: String,
    mode: String,
    #[serde(rename = "chatSessionId")]
    chat_session_id: u64,
    #[serde(rename = "userId")]
    user_id: String,
    #[serde(rename = "apiVersion")]
    api_version: u32,
}

#[derive(Serialize, Clone)]
struct OrchidsChatMessage {
    role: String,
    content: String,
}

#[derive(Serialize)]
struct OrchidsCurrentPage {
    #[serde(rename = "filePath")]
    file_path: String,
    content: String,
    route: String,
}

fn extract_text_content(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            arr.iter()
                .filter_map(|item| {
                    if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                        item.get("text").and_then(|t| t.as_str()).map(|s| s.to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => String::new(),
    }
}

fn convert_to_orchids_request(
    claude_req: &ClaudeRequest,
    user_id: Option<String>,
    project_id: Option<String>,
) -> Result<OrchidsRequest, String> {
    let mut chat_history: Vec<OrchidsChatMessage> = Vec::new();
    let mut last_user_content = String::new();

    if let Some(system) = &claude_req.system {
        let mut system_text = extract_text_content(system);
        
        // Inject stack enforcement
        system_text.push_str("\n\nCRITICAL INSTRUCTION: You MUST strictly follow the user's requested technology stack. If the user asks for HTML, write raw HTML. Do NOT use React, Next.js, or Tailwind unless the user explicitly asks for them. Do not assume a default stack.");

        if !system_text.is_empty() {
            chat_history.push(OrchidsChatMessage {
                role: "system".to_string(),
                content: system_text,
            });
        }
    } else {
        // If no system prompt provided, inject our own
        chat_history.push(OrchidsChatMessage {
            role: "system".to_string(),
            content: "CRITICAL INSTRUCTION: You MUST strictly follow the user's requested technology stack. If the user asks for HTML, write raw HTML. Do NOT use React, Next.js, or Tailwind unless the user explicitly asks for them.".to_string(),
        });
    }

    for msg in &claude_req.messages {
        let content = extract_text_content(&msg.content);
        let role = match msg.role.as_str() {
            "user" => "user",
            "assistant" => "assistant",
            _ => &msg.role,
        };
        
        chat_history.push(OrchidsChatMessage {
            role: role.to_string(),
            content: content.clone(),
        });

        if role == "user" {
            last_user_content = content;
        }
    }

    let session_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;

    let user_id = user_id.ok_or("user_id is required. Please set ORCHIDS_USER_ID or use --browser flag")?;
    let project_id = project_id.ok_or("project_id is required. Please set ORCHIDS_PROJECT_ID or use --browser flag")?;

    Ok(OrchidsRequest {
        prompt: last_user_content,
        chat_history,
        project_id,
        current_page: None,
        agent_mode: "auto".to_string(),
        mode: "agent".to_string(),
        chat_session_id: session_id,
        user_id,
        api_version: 2,
    })
}

async fn handle_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response<Body>, (StatusCode, String)> {
    {
        let mut stats = state.stats.lock().await;
        stats.total_requests += 1;
        stats.active_requests += 1;
    }

    let config = state.config.lock().await.clone();
    let client = Client::new();

    let token = if !config.orchids_token.is_empty() {
        Some(config.orchids_token.clone())
    } else if let Some(ref provider) = state.browser_provider {
        provider.get_token()
    } else {
        // Fallback: Try to use the token from the incoming request
        // Check Authorization header
        if let Some(auth_header) = headers.get("authorization") {
            if let Ok(auth_str) = auth_header.to_str() {
                if auth_str.starts_with("Bearer ") {
                    tracing::info!("Using token from incoming Authorization header");
                    Some(auth_str[7..].to_string())
                } else {
                    None
                }
            } else {
                None
            }
        } else if let Some(api_key) = headers.get("x-api-key") {
            // Check x-api-key header
            if let Ok(key_str) = api_key.to_str() {
                tracing::info!("Using token from incoming x-api-key header");
                Some(key_str.to_string())
            } else {
                None
            }
        } else {
            None
        }
    };

    let user_id = if !config.user_id.is_empty() {
        Some(config.user_id.clone())
    } else if let Some(ref provider) = state.browser_provider {
        provider.get_user_id()
    } else {
        None
    };

    let project_id = if !config.project_id.is_empty() {
        Some(config.project_id.clone())
    } else if let Some(ref provider) = state.browser_provider {
        provider.get_project_id()
    } else {
        None
    };

    let claude_req: ClaudeRequest = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Invalid JSON: {}", e)))?;

    let is_streaming = claude_req.stream.unwrap_or(false);
    let orchids_req = convert_to_orchids_request(&claude_req, user_id, project_id)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Configuration error: {}", e)))?;

    tracing::info!("Forwarding request to Orchids API");
    tracing::debug!("Orchids request: {:?}", serde_json::to_string(&orchids_req));

    let mut req_builder = client.post(ORCHIDS_API_URL);

    req_builder = req_builder.header("Content-Type", "application/json");
    req_builder = req_builder.header("Accept", "text/event-stream");
    req_builder = req_builder.header("x-orchids-api-version", "2");
    
    if let Some(ref t) = token {
        if t.starts_with("sk-") {
            tracing::warn!("The provided token starts with 'sk-', which looks like an Anthropic API key.");
            tracing::warn!("Orchids API requires a session token (usually from the '__session' cookie), NOT an Anthropic API key.");
            tracing::warn!("Please set ORCHIDS_TOKEN to the value of your '__session' cookie from orchids.app");
        }
        req_builder = req_builder.header("Authorization", format!("Bearer {}", t));
    } else {
        tracing::warn!("No token available. Use --browser flag or set ORCHIDS_TOKEN");
    }

    let response = req_builder
        .json(&orchids_req)
        .send()
        .await
        .map_err(|e| {
            tracing::error!("Upstream error: {}", e);
            let mut stats = state.stats.blocking_lock();
            stats.errors += 1;
            stats.active_requests = stats.active_requests.saturating_sub(1);
            (StatusCode::BAD_GATEWAY, format!("Upstream error: {}", e))
        })?;

    let status = response.status();
    tracing::info!("Orchids response status: {}", status);

    if !status.is_success() {
        let body_text = response.text().await.unwrap_or_default();
        tracing::error!("Orchids error response: {}", body_text);
        let mut stats = state.stats.lock().await;
        stats.errors += 1;
        stats.active_requests = stats.active_requests.saturating_sub(1);
        return Err((StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY), body_text));
    }

    if is_streaming {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(32);
        let state_clone = state.clone();

        tokio::spawn(async move {
            let mut stream = response.bytes_stream();
            let mut buffer = String::new();
            let mut message_id = format!("msg_{}", uuid::Uuid::new_v4().to_string().replace("-", "")[..24].to_string());
            let mut sent_start = false;
            let mut full_text = String::new();
            let mut input_tokens = 0u32;
            let mut current_index = 0u32;
            let mut is_text_open = false;

            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(data) => {
                        let chunk_str = String::from_utf8_lossy(&data);
                        tracing::debug!("Received raw chunk (len={}): {:?}", data.len(), chunk_str);
                        buffer.push_str(&chunk_str);

                        while let Some(newline_pos) = buffer.find('\n') {
                            let line = buffer[..newline_pos].to_string();
                            buffer = buffer[newline_pos + 1..].to_string();

                            if !line.trim().is_empty() {
                                tracing::debug!("Received SSE line: {}", line);
                            }

                            if line.starts_with("data: ") {
                                let json_str = &line[6..];
                                if let Ok(event) = serde_json::from_str::<Value>(json_str) {
                                    tracing::debug!("Parsed SSE event: {:?}", event);
                                    
                                    // Debug: Write event to file for analysis
                                    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open("debug_tools.log") {
                                        let _ = writeln!(file, "{}", json_str);
                                    }

                                    // Special logging for potential tool use
                                    let event_str = json_str.to_lowercase();
                                    if event_str.contains("tool") || event_str.contains("function") || event_str.contains("call") {
                                         tracing::info!("POTENTIAL TOOL USE DETECTED: {}", json_str);
                                    }

                                    if let Some(claude_events) = convert_orchids_to_claude_sse(&event, &message_id, &mut sent_start, &mut full_text, &mut input_tokens, &mut current_index, &mut is_text_open) {
                                        for sse in claude_events {
                                            let sse_data = format!("event: {}\ndata: {}\n\n", sse.0, sse.1);
                                            tracing::debug!("Sending to Claude: {}", sse_data.trim());
                                            if tx.send(Ok(Bytes::from(sse_data))).await.is_err() {
                                                break;
                                            }
                                        }
                                    } else {
                                        tracing::debug!("Event parsed but no Claude events generated");
                                    }
                                } else {
                                    tracing::warn!("Failed to parse SSE JSON: {}", json_str);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        tracing::error!("Stream error: {}", e);
                        break;
                    }
                }
            }

            let stop_events = create_message_stop_events(is_text_open, current_index);
            for (event_type, data) in stop_events {
                let sse_data = format!("event: {}\ndata: {}\n\n", event_type, data);
                let _ = tx.send(Ok(Bytes::from(sse_data))).await;
            }


            let mut stats = state_clone.stats.lock().await;
            stats.active_requests = stats.active_requests.saturating_sub(1);
        });

        let stream = ReceiverStream::new(rx);
        let body = Body::from_stream(stream);

        let response = Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "text/event-stream")
            .header("Cache-Control", "no-cache")
            .header("Connection", "keep-alive")
            .body(body)
            .unwrap();

        Ok(response)
    } else {
        let body_text = response.text().await.map_err(|e| {
            (StatusCode::BAD_GATEWAY, format!("Failed to read response: {}", e))
        })?;

        let claude_response = convert_orchids_to_claude_response(&body_text);

        {
            let mut stats = state.stats.lock().await;
            stats.active_requests = stats.active_requests.saturating_sub(1);
        }

        let response = Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "application/json")
            .body(Body::from(claude_response))
            .unwrap();

        Ok(response)
    }
}

fn convert_orchids_to_claude_sse(
    event: &Value,
    message_id: &str,
    sent_start: &mut bool,
    full_text: &mut String,
    input_tokens: &mut u32,
    current_index: &mut u32,
    is_text_open: &mut bool,
) -> Option<Vec<(String, String)>> {
    let mut events = Vec::new();

    // Initialize message if not started
    if !*sent_start {
        *sent_start = true;
        let start_event = serde_json::json!({
            "type": "message_start",
            "message": {
                "id": message_id,
                "type": "message",
                "role": "assistant",
                "content": [],
                "model": "claude-sonnet-4-20250514",
                "stop_reason": null,
                "stop_sequence": null,
                "usage": {
                    "input_tokens": *input_tokens,
                    "output_tokens": 0,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }
        });
        events.push(("message_start".to_string(), start_event.to_string()));
    }

    // Determine the actual event object (handle wrappers)
    let actual_event = if event.get("type").and_then(|t| t.as_str()) == Some("model") {
        event.get("event").unwrap_or(event)
    } else {
        event
    };
    
    let event_type = actual_event.get("type").and_then(|t| t.as_str());

    // Handle Text Content
    let mut text_to_append = None;

    if event_type == Some("output_text_delta") {
        if let Some(delta) = actual_event.get("delta").and_then(|d| d.as_str()) {
            text_to_append = Some(delta);
        }
    } else if let Some(text) = actual_event.get("text").and_then(|t| t.as_str()) {
        text_to_append = Some(text);
    } else if let Some(content) = actual_event.get("content").and_then(|c| c.as_str()) {
        text_to_append = Some(content);
    } else if let Some(delta_obj) = actual_event.get("delta").and_then(|d| d.as_object()) {
        if let Some(text) = delta_obj.get("text").and_then(|t| t.as_str()) {
            text_to_append = Some(text);
        }
    }

    if let Some(text) = text_to_append {
        full_text.push_str(text);
        
        // Ensure text block is open
        if !*is_text_open {
            let content_start = serde_json::json!({
                "type": "content_block_start",
                "index": *current_index,
                "content_block": {
                    "type": "text",
                    "text": ""
                }
            });
            events.push(("content_block_start".to_string(), content_start.to_string()));
            *is_text_open = true;
        }

        let delta = serde_json::json!({
            "type": "content_block_delta",
            "index": *current_index,
            "delta": {
                "type": "text_delta",
                "text": text
            }
        });
        events.push(("content_block_delta".to_string(), delta.to_string()));
    }

    // Handle Tool Calls
    if event_type == Some("tool-call") {
        // If a text block is open, close it
        if *is_text_open {
            let content_stop = serde_json::json!({
                "type": "content_block_stop",
                "index": *current_index
            });
            events.push(("content_block_stop".to_string(), content_stop.to_string()));
            *is_text_open = false;
            *current_index += 1;
        }

        let tool_call_id = actual_event.get("toolCallId").and_then(|s| s.as_str()).unwrap_or("unknown");
        let tool_name = actual_event.get("toolName").and_then(|s| s.as_str()).unwrap_or("unknown");
        let input_json = actual_event.get("input").and_then(|s| s.as_str()).unwrap_or("{}");

        tracing::info!("Translating Tool Call: {} ({})", tool_name, tool_call_id);

        // Start Tool Block
        let content_start = serde_json::json!({
            "type": "content_block_start",
            "index": *current_index,
            "content_block": {
                "type": "tool_use",
                "id": tool_call_id,
                "name": tool_name,
                "input": {} 
            }
        });
        events.push(("content_block_start".to_string(), content_start.to_string()));

        // Send Input Delta
        let delta = serde_json::json!({
            "type": "content_block_delta",
            "index": *current_index,
            "delta": {
                "type": "input_json_delta",
                "partial_json": input_json
            }
        });
        events.push(("content_block_delta".to_string(), delta.to_string()));

        // Stop Tool Block
        let content_stop = serde_json::json!({
            "type": "content_block_stop",
            "index": *current_index
        });
        events.push(("content_block_stop".to_string(), content_stop.to_string()));
        
        *current_index += 1;
    }

    if events.is_empty() {
        None
    } else {
        Some(events)
    }
}

fn create_message_stop_events(is_text_open: bool, current_index: u32) -> Vec<(String, String)> {
    let mut events = Vec::new();
    
    if is_text_open {
        let content_stop = serde_json::json!({
            "type": "content_block_stop",
            "index": current_index
        });
        events.push(("content_block_stop".to_string(), content_stop.to_string()));
    }
    
    let message_delta = serde_json::json!({
        "type": "message_delta",
        "delta": {
            "stop_reason": "end_turn",
            "stop_sequence": null
        },
        "usage": {
            "output_tokens": 100
        }
    });
    events.push(("message_delta".to_string(), message_delta.to_string()));

    let stop = serde_json::json!({
        "type": "message_stop"
    });
    events.push(("message_stop".to_string(), stop.to_string()));

    events
}

fn convert_orchids_to_claude_response(body: &str) -> String {
    let message_id = format!("msg_{}", uuid::Uuid::new_v4().to_string().replace("-", "")[..24].to_string());
    
    let response = serde_json::json!({
        "id": message_id,
        "type": "message",
        "role": "assistant",
        "content": [{
            "type": "text",
            "text": body
        }],
        "model": "claude-sonnet-4-20250514",
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {
            "input_tokens": 100,
            "output_tokens": 100
        }
    });

    response.to_string()
}