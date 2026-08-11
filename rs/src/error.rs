pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("csvs: {0:?}")]
    Csvs(csvs::Error),
    #[error("git: {0}")]
    Git(String),
    #[error("no remote {0:?} under refs/rihla")]
    NoRemote(String),
    #[error("no csvs dataset (.csvs.csv or csvs/.csvs.csv) in {0}")]
    NoDataset(String),
    #[error("uncommitted changes in {0}: commit them or pull with --force")]
    Dirty(String),
    #[error("no such flag: {0}")]
    NoFlag(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Csv(#[from] csv::Error),
}

impl From<csvs::Error> for Error {
    fn from(e: csvs::Error) -> Self {
        Error::Csvs(e)
    }
}
