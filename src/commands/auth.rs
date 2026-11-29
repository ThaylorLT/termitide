use crate::{api, auth, config::Config};
use anyhow::{bail, Context, Result};
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_secs(2);

pub async fn login(config: &Config) -> Result<()> {
    let client = api::unauthenticated_client(config);
    let device_auth = client
        .device_authorization()
        .await
        .context("starting the TIDAL device flow")?;

    eprintln!("Visit:      {}", device_auth.url);
    eprintln!("Enter code: {}", device_auth.user_code);
    let _ = open::that_detached(&device_auth.url);
    eprintln!("Waiting for you to authorize in the browser...");

    let secret = config.client_secret();
    let deadline = Instant::now() + Duration::from_secs(device_auth.expires_in);
    let token = loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        match client.authorize(&device_auth.device_code, &secret).await {
            Ok(token) => break token,
            Err(tidalrs::Error::TidalApiError(e)) if e.status == 400 => {
                if Instant::now() >= deadline {
                    bail!(
                        "the login code expired before it was authorized; run `termitide auth login` again"
                    );
                }
            }
            Err(e) => return Err(e).context("completing the TIDAL device flow"),
        }
    };

    let authz = token
        .authz()
        .context("TIDAL did not return a refresh token")?;
    auth::save(&auth::StoredAuth {
        access_token: authz.access_token,
        refresh_token: authz.refresh_token,
        user_id: authz.user_id,
        country_code: authz.country_code,
        username: Some(token.user.username.clone()),
        email: Some(token.user.email.clone()),
    })?;

    println!(
        "Logged in as {} (user {})",
        token.user.username, token.user.user_id
    );
    Ok(())
}

pub fn logout() -> Result<()> {
    if auth::delete()? {
        println!("Logged out; stored credentials deleted.");
    } else {
        println!("No stored credentials to delete.");
    }
    Ok(())
}

pub fn status(json: bool) -> Result<()> {
    match auth::load()? {
        Some(stored) => {
            if json {
                crate::output::print_json(&serde_json::json!({
                    "logged_in": true,
                    "user_id": stored.user_id,
                    "username": stored.username,
                    "email": stored.email,
                    "country": stored.country_code,
                }))?;
            } else {
                println!(
                    "Logged in as {} (user {}, country {})",
                    stored.username.as_deref().unwrap_or("<unknown>"),
                    stored.user_id,
                    stored.country_code.as_deref().unwrap_or("?"),
                );
            }
        }
        None => {
            if json {
                crate::output::print_json(&serde_json::json!({ "logged_in": false }))?;
            } else {
                println!("Not logged in. Run: termitide auth login");
            }
        }
    }
    Ok(())
}
