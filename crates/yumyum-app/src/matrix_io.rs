//! Download or read a draft matrix without surfacing a missing release as an error.

use std::path::Path;
use std::time::Duration;

use yumyum_core::{DraftMatrix, DraftMatrixIndex};

pub(crate) struct DecodedMatrix {
    pub matrix: DraftMatrix,
    pub index: DraftMatrixIndex,
}

#[derive(Debug)]
pub(crate) enum MatrixFetchFailure {
    NotFound,
    Offline,
    Other(String),
}

impl std::fmt::Display for MatrixFetchFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => formatter.write_str("not published"),
            Self::Offline => formatter.write_str("offline"),
            Self::Other(message) => formatter.write_str(message),
        }
    }
}

pub(crate) fn decode_matrix(bytes: &[u8]) -> Result<DecodedMatrix, MatrixFetchFailure> {
    let matrix =
        DraftMatrix::from_bytes(bytes).map_err(|err| MatrixFetchFailure::Other(err.to_string()))?;
    let index = matrix.index();
    Ok(DecodedMatrix { matrix, index })
}

pub(crate) async fn download_matrix(url: &str) -> Result<Vec<u8>, MatrixFetchFailure> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(45))
        .connect_timeout(Duration::from_secs(8))
        .user_agent("YumYum.gg/0.1")
        .build()
        .map_err(|err| MatrixFetchFailure::Other(err.to_string()))?;
    let response = match client.get(url).send().await {
        Ok(response) => response,
        Err(err) if err.is_timeout() || err.is_connect() => {
            return Err(MatrixFetchFailure::Offline);
        }
        Err(err) => return Err(MatrixFetchFailure::Other(err.to_string())),
    };
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(MatrixFetchFailure::NotFound);
    }
    if status.is_server_error()
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        return Err(MatrixFetchFailure::Offline);
    }
    if !status.is_success() {
        return Err(MatrixFetchFailure::Other(format!("HTTP {status}")));
    }
    match response.bytes().await {
        Ok(bytes) => Ok(bytes.to_vec()),
        Err(err) if err.is_timeout() || err.is_connect() => Err(MatrixFetchFailure::Offline),
        Err(err) => Err(MatrixFetchFailure::Other(err.to_string())),
    }
}

pub(crate) async fn read_matrix_file(path: &Path) -> Result<Vec<u8>, MatrixFetchFailure> {
    tokio::fs::read(path).await.map_err(|err| {
        MatrixFetchFailure::Other(format!("Couldn't read {}: {err}", path.display()))
    })
}
