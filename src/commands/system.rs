use crate::{install, output, updater};
use anyhow::Result;

pub fn path_add() -> Result<()> {
    let msg = install::add_to_path()?;
    println!("{msg}");
    Ok(())
}

pub fn path_remove() -> Result<()> {
    let msg = install::remove_from_path()?;
    println!("{msg}");
    Ok(())
}

pub fn path_status(json: bool) -> Result<()> {
    let status = install::status()?;
    if json {
        return output::print_json(&serde_json::json!({
            "current_exe": status.current_exe.display().to_string(),
            "install_dir": status.install_dir.display().to_string(),
            "installed_exe": status.installed_exe.display().to_string(),
            "exe_installed": status.exe_installed,
            "in_current_path": status.in_current_path,
            "configured_targets": status.configured_targets,
        }));
    }

    println!("Running binary:    {}", status.current_exe.display());
    println!("Install folder:    {}", status.install_dir.display());
    println!(
        "Installed binary:  {} ({})",
        status.installed_exe.display(),
        if status.exe_installed {
            "installed"
        } else {
            "not installed — run `termitide path add`"
        }
    );
    println!(
        "Active in PATH:    {}",
        if status.in_current_path { "yes" } else { "no" }
    );
    if status.configured_targets.is_empty() {
        println!("Persisted in:      not configured (run `termitide path add`)");
    } else {
        println!("Persisted in:      {}", status.configured_targets.join(", "));
    }
    Ok(())
}

pub async fn update(check_only: bool, force: bool, json: bool) -> Result<()> {
    if !json && !check_only {
        println!("Checking GitHub Releases for the latest termitide version...");
    }

    let outcome = updater::run_update(check_only, force).await?;

    if json {
        let payload = match &outcome {
            updater::UpdateOutcome::AlreadyUpToDate { current, latest } => serde_json::json!({
                "status": "up_to_date",
                "current": current,
                "latest": latest,
            }),
            updater::UpdateOutcome::Available {
                current,
                latest,
                url,
            } => serde_json::json!({
                "status": "update_available",
                "current": current,
                "latest": latest,
                "url": url,
            }),
            updater::UpdateOutcome::Updated { from, to, url } => serde_json::json!({
                "status": "updated",
                "from": from,
                "to": to,
                "url": url,
            }),
        };
        return output::print_json(&payload);
    }

    match outcome {
        updater::UpdateOutcome::AlreadyUpToDate { current, latest } => {
            println!("termitide {current} is already up to date (latest: {latest}).");
        }
        updater::UpdateOutcome::Available {
            current,
            latest,
            url,
        } => {
            println!("Update available: {current} -> {latest}");
            println!("Release: {url}");
            println!("Run `termitide update` to download and install automatically.");
        }
        updater::UpdateOutcome::Updated { from, to, url } => {
            println!("Updated termitide: {from} -> {to}!");
            println!("Release notes: {url}");
            println!("Restart termitide to use the new version.");
        }
    }
    Ok(())
}
