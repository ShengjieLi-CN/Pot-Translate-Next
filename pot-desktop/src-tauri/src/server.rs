use crate::bridge::{is_allowed_origin, is_daemon_ready, request_daemon};
use crate::config::{get, set};
use crate::window::*;
use log::{info, warn};
use serde_json::{json, Value};
use std::io::Read;
use std::thread;
use std::time::Duration;
use tauri::api::notification;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const MAX_API_BODY_BYTES: usize = 2 * 1024 * 1024;

pub fn start_server() {
    let port = match get("server_port") {
        Some(v) => v.as_i64().unwrap(),
        None => {
            set("server_port", 60828);
            60828
        }
    };
    thread::spawn(move || {
        let server = match Server::http(format!("127.0.0.1:{port}")) {
            Ok(v) => v,
            Err(e) => {
                let _ = notification::Notification::new("com.pot-spp.com")
                    .title("Server start failed")
                    .body("Please Change Server Port and restart the application")
                    .show();
                warn!("Server start failed: {}", e);
                return;
            }
        };
        for request in server.incoming_requests() {
            if request.url().starts_with("/api/") {
                thread::spawn(move || {
                    handle_api_request(request, port);
                });
            } else {
                http_handle(request);
            }
        }
    });
}

fn request_origin(request: &Request) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Origin"))
        .map(|h| h.value.as_str().to_string())
}

fn attach_cors_headers<R: Read>(mut response: Response<R>, origin: Option<&str>) -> Response<R> {
    let allow_origin = match origin {
        Some(o) if !o.trim().is_empty() => o,
        _ => "*",
    };
    if let Ok(header) = Header::from_bytes(&b"Access-Control-Allow-Origin"[..], allow_origin.as_bytes()) {
        response.add_header(header);
    }
    if let Ok(header) = Header::from_bytes(
        &b"Access-Control-Allow-Methods"[..],
        &b"GET, POST, OPTIONS"[..],
    ) {
        response.add_header(header);
    }
    if let Ok(header) = Header::from_bytes(
        &b"Access-Control-Allow-Headers"[..],
        &b"Content-Type, Accept"[..],
    ) {
        response.add_header(header);
    }
    if let Ok(header) = Header::from_bytes(&b"Access-Control-Allow-Private-Network"[..], &b"true"[..]) {
        response.add_header(header);
    }
    if let Ok(header) = Header::from_bytes(&b"Vary"[..], &b"Origin"[..]) {
        response.add_header(header);
    }
    response
}

fn respond_json(request: Request, status: u16, body: Value, origin: Option<&str>) {
    let mut response = Response::from_string(body.to_string()).with_status_code(StatusCode(status));
    if let Ok(header) = Header::from_bytes(
        &b"Content-Type"[..],
        &b"application/json; charset=utf-8"[..],
    ) {
        response.add_header(header);
    }
    let response = attach_cors_headers(response, origin);
    let _ = request.respond(response);
}

fn read_json_body(request: &mut Request) -> Result<Value, (u16, String)> {
    let mut raw = Vec::new();
    request
        .as_reader()
        .take((MAX_API_BODY_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| (400, format!("读取请求体失败: {e}")))?;
    if raw.len() > MAX_API_BODY_BYTES {
        return Err((413, "请求体过大".to_string()));
    }
    if raw.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&raw).map_err(|e| (400, format!("JSON 解析失败: {e}")))
}

fn handle_api_request(mut request: Request, port: i64) {
    let origin = request_origin(&request);
    if let Some(ref o) = origin {
        if !is_allowed_origin(o) {
            respond_json(
                request,
                403,
                json!({ "ok": false, "error": "Origin not allowed" }),
                None,
            );
            return;
        }
    }

    let origin_ref = origin.as_deref();
    if matches!(request.method(), Method::Options) {
        let response = attach_cors_headers(
            Response::empty(StatusCode(204)),
            origin_ref,
        );
        let _ = request.respond(response);
        return;
    }

    let path = request
        .url()
        .split('?')
        .next()
        .unwrap_or("")
        .to_string();
    let method = request.method().clone();
    info!("Handle API {} {}", method, path);

    match (method, path.as_str()) {
        (Method::Get, "/api/v1/health") => {
            respond_json(
                request,
                200,
                json!({
                    "ok": true,
                    "app": "Pot-Translate-Next",
                    "version": env!("CARGO_PKG_VERSION"),
                    "port": port,
                    "daemonReady": is_daemon_ready(),
                }),
                origin_ref,
            );
        }
        (Method::Get, "/api/v1/services") => {
            match request_daemon("services", json!({}), Duration::from_secs(15)) {
                Ok(mut data) => {
                    if let Some(obj) = data.as_object_mut() {
                        obj.insert("ok".to_string(), json!(true));
                        obj.insert("version".to_string(), json!(env!("CARGO_PKG_VERSION")));
                    }
                    respond_json(request, 200, data, origin_ref);
                }
                Err((status, error)) => {
                    respond_json(
                        request,
                        status,
                        json!({ "ok": false, "error": error }),
                        origin_ref,
                    );
                }
            }
        }
        (Method::Post, "/api/v1/detect") => match read_json_body(&mut request) {
            Ok(payload) => match request_daemon("detect", payload, Duration::from_secs(15)) {
                Ok(mut data) => {
                    if let Some(obj) = data.as_object_mut() {
                        obj.insert("ok".to_string(), json!(true));
                    }
                    respond_json(request, 200, data, origin_ref);
                }
                Err((status, error)) => {
                    respond_json(
                        request,
                        status,
                        json!({ "ok": false, "error": error }),
                        origin_ref,
                    );
                }
            },
            Err((status, error)) => {
                respond_json(
                    request,
                    status,
                    json!({ "ok": false, "error": error }),
                    origin_ref,
                );
            }
        },
        (Method::Post, "/api/v1/translate") => match read_json_body(&mut request) {
            Ok(payload) => match request_daemon("translate", payload, Duration::from_secs(90)) {
                Ok(mut data) => {
                    if let Some(obj) = data.as_object_mut() {
                        obj.insert("ok".to_string(), json!(true));
                    }
                    respond_json(request, 200, data, origin_ref);
                }
                Err((status, error)) => {
                    respond_json(
                        request,
                        status,
                        json!({ "ok": false, "error": error }),
                        origin_ref,
                    );
                }
            },
            Err((status, error)) => {
                respond_json(
                    request,
                    status,
                    json!({ "ok": false, "error": error }),
                    origin_ref,
                );
            }
        },
        (Method::Post, "/api/v1/open-config") | (Method::Get, "/api/v1/open-config") => {
            config_window();
            respond_json(request, 200, json!({ "ok": true }), origin_ref);
        }
        _ => {
            respond_json(
                request,
                404,
                json!({ "ok": false, "error": format!("Unknown API route: {path}") }),
                origin_ref,
            );
        }
    }
}

fn http_handle(request: Request) {
    info!("Handle {} request", request.url());
    match request.url() {
        "/" => handle_translate(request),
        "/config" => handle_config(request),
        // Read-only diagnostics contain counters/state, never selected text.
        "/selection_status" => {
            let _ = request.respond(Response::from_string(
                crate::selection_translate::selection_status().to_string(),
            ));
        }
        "/translate" => handle_translate(request),
        "/selection_translate" => handle_selection_translate(request),
        "/input_translate" => handle_input_translate(request),
        "/ocr_recognize" => handle_ocr_recognize(request),
        "/ocr_translate" => handle_ocr_translate(request),
        "/ocr_recognize?screenshot=false" => handle_ocr_recognize(request),
        "/ocr_translate?screenshot=false" => handle_ocr_translate(request),
        "/ocr_recognize?screenshot=true" => handle_ocr_recognize(request),
        "/ocr_translate?screenshot=true" => handle_ocr_translate(request),
        _ => warn!("Unknown request url: {}", request.url()),
    }
}

fn handle_config(request: Request) {
    config_window();
    response_ok(request);
}

fn handle_translate(mut request: Request) {
    let mut content = String::new();
    let _ = request.as_reader().read_to_string(&mut content);
    text_translate(content);
    response_ok(request);
}

fn handle_selection_translate(request: Request) {
    selection_translate();
    response_ok(request);
}

fn handle_input_translate(request: Request) {
    input_translate();
    response_ok(request);
}

fn handle_ocr_recognize(request: Request) {
    if request.url().ends_with("false") {
        recognize_window();
    } else {
        ocr_recognize();
    }
    response_ok(request);
}

fn handle_ocr_translate(request: Request) {
    if request.url().ends_with("false") {
        image_translate();
    } else {
        ocr_translate();
    }
    response_ok(request);
}

fn response_ok(request: Request) {
    let response = Response::from_string("ok");
    let _ = request.respond(response);
}
