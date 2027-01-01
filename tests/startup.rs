//! Starts the program and checks what it reports when it cannot read the secrets.

use std::process::Command;
use std::thread;

use tiny_http::{Response, Server};

/// Start the bot with an SSM that gives this answer, and return everything it prints.
fn start_with_ssm_answering(status: u16, body: &'static str) -> String {
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    thread::spawn(move || {
        for request in server.incoming_requests() {
            let response = Response::from_string(body).with_status_code(status);
            let _ = request.respond(response);
        }
    });
    let output = Command::new(env!("CARGO_BIN_EXE_bootstrap"))
        .env_clear()
        .env("AWS_REGION", "us-east-1")
        .env("AWS_ACCESS_KEY_ID", "test")
        .env("AWS_SECRET_ACCESS_KEY", "test")
        .env("AWS_ENDPOINT_URL_SSM", url)
        .env("CITADOR_TOKEN_PARAMETER", "/token")
        .env("CITADOR_WEBHOOK_SECRET_PARAMETER", "/webhook-secret")
        .output()
        .unwrap();
    assert!(!output.status.success());
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

#[test]
fn an_invalid_answer_from_ssm_is_not_printed() {
    let output = start_with_ssm_answering(
        200,
        r#"{"Parameters": [{"Name": "/token", "Value": "the-token"},,"#,
    );
    assert!(output.contains("could not read the secrets"), "{output}");
    assert!(!output.contains("the-token"), "{output}");
}

#[test]
fn a_missing_secret_is_reported_without_printing_the_other() {
    let output = start_with_ssm_answering(
        200,
        r#"{"Parameters": [{"Name": "/token", "Value": "the-token"}]}"#,
    );
    assert!(output.contains("/webhook-secret is missing"), "{output}");
    assert!(!output.contains("the-token"), "{output}");
}

#[test]
fn a_refusal_from_ssm_is_reported() {
    let output = start_with_ssm_answering(400, r#"{"__type": "AccessDeniedException"}"#);
    assert!(output.contains("AccessDeniedException"), "{output}");
}
