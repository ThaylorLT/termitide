use crate::cli::AppCommand;
use crate::desktop::{self, MediaAction};
use anyhow::Result;

pub fn run(command: &AppCommand) -> Result<()> {
    match command {
        AppCommand::PlayPause => {
            desktop::send(MediaAction::PlayPause)?;
            println!("Sent play/pause to the desktop app.");
        }
        AppCommand::Next => {
            desktop::send(MediaAction::Next)?;
            println!("Sent next-track to the desktop app.");
        }
        AppCommand::Prev => {
            desktop::send(MediaAction::Prev)?;
            println!("Sent previous-track to the desktop app.");
        }
        AppCommand::Status => desktop::status()?,
    }
    Ok(())
}
