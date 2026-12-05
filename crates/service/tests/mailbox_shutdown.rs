//! The Service exits when the app goes away, with the mailbox migration and
//! backup services open: both hold the sync engine, whose search handle
//! kept the search writer, and with it the whole shutdown, waiting forever.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use service_api::{
    BackupStatusParams, BoundedLineReader, JsonRpcRequest, MigrationStatusParams,
    ParsedServiceMessage, RequestParams, ServiceResponse, parse_service_message, write_message,
};
use tokio::io::DuplexStream;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn failed(message: impl Into<String>) -> Box<dyn std::error::Error> {
    std::io::Error::other(message.into()).into()
}

/// One IPC round trip; notifications before the answer are skipped.
async fn request(
    stdin: &mut DuplexStream,
    stdout: &mut BoundedLineReader<DuplexStream>,
    id: u64,
    params: RequestParams,
) -> TestResult<Value> {
    let method = params.method_name();
    write_message(&JsonRpcRequest::new(id, &params), stdin).await?;
    loop {
        let line = stdout
            .next_line()
            .await?
            .ok_or_else(|| failed("service closed its output"))?;
        if let ParsedServiceMessage::Response {
            id: Some(answered),
            response,
        } = parse_service_message(&line).map_err(|e| failed(format!("bad frame: {e}")))?
            && answered == id
        {
            return match response {
                ServiceResponse::Success(value) => Ok(value),
                ServiceResponse::Error(error) => Err(failed(format!("{method}: {error:?}"))),
            };
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_exits_once_the_app_is_gone_with_migrations_and_backups_open() -> TestResult {
    let data_dir: PathBuf = std::env::current_dir()?.join("target").join(format!(
        "mailbox-shutdown-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&data_dir);
    let config = dev_seed::config::Config {
        threads: 10,
        accounts: 1,
        chats: 0,
        ..dev_seed::config::Config::default()
    };
    dev_seed::seed_database(&config, &data_dir)?;

    let (mut stdin, service_stdin) = tokio::io::duplex(1024 * 1024);
    let (service_stdout, stdout) = tokio::io::duplex(1024 * 1024);
    let service = tokio::spawn(service::run_service_with_io_and_config(
        service_stdin,
        service_stdout,
        data_dir.clone(),
        service::DispatchConfig {
            mcp_token_in_memory: true,
            ..service::DispatchConfig::default()
        },
    ));
    let mut stdout = BoundedLineReader::new(stdout, service_api::MAX_FRAME_BYTES);

    request(&mut stdin, &mut stdout, 1, RequestParams::BootReady).await?;
    request(
        &mut stdin,
        &mut stdout,
        2,
        RequestParams::MigrationStatus {
            params: MigrationStatusParams {},
        },
    )
    .await?;
    request(
        &mut stdin,
        &mut stdout,
        3,
        RequestParams::BackupStatus {
            params: BackupStatusParams {},
        },
    )
    .await?;

    // The app quits: its end of the pipe closes.
    drop(stdin);
    drop(stdout);
    let exit = tokio::time::timeout(Duration::from_secs(30), service).await;
    let _ = std::fs::remove_dir_all(&data_dir);
    let exit_code =
        exit.map_err(|_| failed("the service still runs 30 s after the app left"))??;
    assert_eq!(exit_code, 0);
    Ok(())
}
