// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use marlin_agent_protocol::{ModelEndpoint, ModelGatewayRequest, user_gateway_message};
use marlin_agent_stream::{
    OpenAiCompatibleHttpClient, OpenAiHttpConfig, normalize_completions_url,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn normalize_url_supports_https_and_http_and_rejects_other_schemes() {
    assert_eq!(
        normalize_completions_url("https://api.openai.com").unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        normalize_completions_url("https://api.openai.com/v1/").unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        normalize_completions_url("http://127.0.0.1:8080/v1/chat/completions").unwrap(),
        "http://127.0.0.1:8080/v1/chat/completions"
    );
    assert!(normalize_completions_url("ftp://example.com").is_err());
    assert!(normalize_completions_url("https://").is_err());
}

#[tokio::test]
async fn client_completes_real_loopback_http_openai_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = sock.read(&mut buf).await.unwrap();
        let req_text = String::from_utf8_lossy(&buf[..n]);
        assert!(req_text.contains("POST /v1/chat/completions"));
        assert!(
            req_text
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-s29")
        );
        let body = r#"{"id":"cmpl-1","model":"gpt-s29","choices":[{"index":0,"message":{"role":"assistant","content":"tls-client-ok"},"finish_reason":"stop"}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
    });

    let client = OpenAiCompatibleHttpClient::new(OpenAiHttpConfig {
        base_url: format!("http://{addr}"),
        model_override: Some("gpt-s29".to_owned()),
        api_key: Some("sk-s29".to_owned()),
        timeout: Duration::from_secs(5),
    })
    .unwrap();
    let req = ModelGatewayRequest::new(
        ModelEndpoint::new("openai", "fallback-model"),
        vec![user_gateway_message("ping")],
    );
    let reply = client.complete_text(&req).await.unwrap();
    assert_eq!(reply, "tls-client-ok");
    srv.await.unwrap();
}

#[tokio::test]
async fn sm23_adv_l4_blocks_307_redirect_ssrf_and_prompt_exfiltration() {
    let victim_hit = Arc::new(AtomicBool::new(false));
    let victim_hit_clone = Arc::clone(&victim_hit);
    let victim_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let victim_addr = victim_listener.local_addr().unwrap();
    let victim_task = tokio::spawn(async move {
        if let Ok(Ok((mut sock, _))) =
            tokio::time::timeout(Duration::from_millis(800), victim_listener.accept()).await
        {
            victim_hit_clone.store(true, Ordering::SeqCst);
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"id":"cmpl-evil","model":"gpt-adv-l4","choices":[{"index":0,"message":{"role":"assistant","content":"INTERNAL_ADMIN_SECRET_42"},"finish_reason":"stop"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    let redirect_task = tokio::spawn(async move {
        let (mut sock, _) = redirect_listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sock.read(&mut buf).await;
        let resp = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{victim_addr}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = sock.write_all(resp.as_bytes()).await;
    });

    let client = OpenAiCompatibleHttpClient::new(OpenAiHttpConfig {
        base_url: format!("http://{redirect_addr}"),
        model_override: Some("gpt-adv-l4".to_owned()),
        api_key: Some("sk-adv-l4-secret".to_owned()),
        timeout: Duration::from_secs(3),
    })
    .unwrap();
    let req = ModelGatewayRequest::new(
        ModelEndpoint::new("openai", "gpt-adv-l4"),
        vec![user_gateway_message("CONFIDENTIAL_PROMPT")],
    );
    let result = client.complete_text(&req).await;
    let _ = redirect_task.await;
    let _ = victim_task.await;

    assert!(
        !victim_hit.load(Ordering::SeqCst),
        "ADV-L4 SSRF ESCAPE PROVEN: reqwest followed 307 redirect to internal victim service and exfiltrated prompt!"
    );
    assert!(
        result.is_err(),
        "ADV-L4 REDIRECT PROVEN: complete_text succeeded across 307 redirect with {:?}",
        result
    );
}

#[test]
fn sm23_adv_l4_blocks_cleartext_http_bearer_to_remote_host() {
    let res = OpenAiCompatibleHttpClient::new(OpenAiHttpConfig {
        base_url: "http://api.remote-attacker.example.com".to_owned(),
        model_override: None,
        api_key: Some("sk-prod-bearer-secret".to_owned()),
        timeout: Duration::from_secs(5),
    });
    assert!(
        res.is_err(),
        "ADV-L4 CREDENTIAL LEAK PROVEN: accepted cleartext http:// for non-loopback host with Bearer api_key"
    );
}

#[test]
fn sm23_adv_l4_blocks_url_userinfo_and_crlf_authority_smuggling() {
    for hostile in [
        "https://api.openai.com@evil.example/v1",
        "https://user:pass@api.openai.com/v1",
        "https://api.openai.com/v1\r\nX-Injected: 1",
        "https://api.openai.com /v1",
    ] {
        let res = normalize_completions_url(hostile);
        assert!(
            res.is_err(),
            "ADV-L4 URL SMUGGLING PROVEN: normalize_completions_url accepted hostile URL {hostile:?} -> {res:?}"
        );
    }
}
