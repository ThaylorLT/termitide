use thiserror::Error;

/// Errors with dedicated exit codes (compatible with TidalCLI).
#[derive(Debug, Error)]
pub enum CliError {
    #[error("Not logged in. Run: termitide auth login")]
    AuthRequired,
    #[error("No active player. Start one with: termitide play <query>")]
    PlayerNotRunning,
}

impl CliError {
    pub fn exit_code(&self) -> i32 {
        match self {
            CliError::AuthRequired => 2,
            CliError::PlayerNotRunning => 3,
        }
    }
}
