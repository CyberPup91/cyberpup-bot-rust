use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use std::error::Error;
use tokio::sync::Mutex;
use tokio::time::{Duration, Instant};

pub type ApiResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const TWITCH_API: &str = "https://api.twitch.tv/helix";
const TWITCH_AUTH: &str = "https://id.twitch.tv/oauth2/token";

pub struct TwitchApi {
    http: Client,
    client_id: String,
    client_secret: String,
    token: Mutex<Option<CachedToken>>,
}

struct CachedToken {
    access_token: String,
    expires_at: Instant,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}

#[derive(Debug, Clone)]
pub struct TwitchStats {
    pub user_id: String,
    pub followers: Option<u64>,
    pub is_live: bool,
    pub viewers: u64,
    pub title: Option<String>,
    pub thumbnail_url: Option<String>,
    pub game_name: Option<String>,
}

impl TwitchApi {
    pub fn from_env(http: Client) -> Result<Self, std::env::VarError> {
        Ok(Self {
            http,
            client_id: std::env::var("TWITCH_CLIENT_ID")?,
            client_secret: std::env::var("TWITCH_CLIENT_SECRET")?,
            token: Mutex::new(None),
        })
    }

    async fn access_token(&self) -> ApiResult<String> {
        let mut cached = self.token.lock().await;

        if let Some(token) = cached.as_ref() {
            if Instant::now() < token.expires_at {
                return Ok(token.access_token.clone());
            }
        }

        let response = self
            .http
            .post(TWITCH_AUTH)
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
            ])
            .send()
            .await
            .map_err(|e| format!("OAuth token request failed: {e}"))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "<failed to read response>".to_string());

            return Err(format!("OAuth token request failed: HTTP {status} - {body}").into());
        }

        let token_data = response
            .json::<TokenResponse>()
            .await
            .map_err(|e| format!("Failed to parse OAuth response: {e}"))?;

        // Refresh five minutes before the actual expiration.
        let expires_in = token_data.expires_in.saturating_sub(300).max(60);

        let token = CachedToken {
            access_token: token_data.access_token.clone(),
            expires_at: Instant::now() + Duration::from_secs(expires_in),
        };

        *cached = Some(token);

        Ok(token_data.access_token)
    }

    async fn refresh_rejected_token(&self, rejected_token: &str) -> ApiResult<String> {
        let mut cached = self.token.lock().await;

        // Only invalidate the token that actually failed.
        // Another task may already have fetched a newer token.
        if cached
            .as_ref()
            .is_some_and(|token| token.access_token == rejected_token)
        {
            *cached = None;
        }

        drop(cached);

        self.access_token().await
    }

    async fn helix_get(&self, endpoint: &str, query: &[(&str, &str)]) -> ApiResult<Response> {
        let mut token = self.access_token().await?;

        for attempt in 0..2 {
            let response = self
                .http
                .get(format!("{TWITCH_API}/{endpoint}"))
                .query(query)
                .bearer_auth(&token)
                .header("Client-Id", &self.client_id)
                .send()
                .await?;

            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                eprintln!(
                    "[TwitchOAuth] Helix returned 401 for /{endpoint}; fetching a new token and retrying."
                );

                token = self.refresh_rejected_token(&token).await?;
                continue;
            }

            if !response.status().is_success() {
                let status = response.status();
                let body = response
                    .text()
                    .await
                    .unwrap_or_else(|_| "<failed to read response>".to_string());

                return Err(
                    format!("Twitch Helix /{endpoint} failed: HTTP {status} - {body}").into(),
                );
            }

            return Ok(response);
        }

        unreachable!("Helix retry loop should always return or error")
    }

    async fn get_user_id(&self, username: &str, cached_id: Option<&str>) -> ApiResult<String> {
        if let Some(id) = cached_id {
            if !id.trim().is_empty() {
                return Ok(id.to_string());
            }
        }

        let response = self.helix_get("users", &[("login", username)]).await?;

        let response: serde_json::Value = response.json().await?;

        let user_id = response["data"][0]["id"]
            .as_str()
            .ok_or("Twitch user was not found")?;

        Ok(user_id.to_string())
    }

    pub async fn get_stats(
        &self,
        username: &str,
        cached_user_id: Option<&str>,
    ) -> ApiResult<TwitchStats> {
        let user_id = self.get_user_id(username, cached_user_id).await?;

        // Get stream status and live information.
        let stream_response = self
            .helix_get("streams", &[("user_id", user_id.as_str())])
            .await?;

        let stream_response: serde_json::Value = stream_response.json().await?;

        let stream = stream_response["data"]
            .as_array()
            .and_then(|streams| streams.first());

        let is_live = stream.is_some();

        let viewers = stream.and_then(|s| s["viewer_count"].as_u64()).unwrap_or(0);

        let title = stream.and_then(|s| s["title"].as_str()).map(str::to_string);

        let thumbnail_url = stream
            .and_then(|s| s["thumbnail_url"].as_str())
            .map(|url| url.replace("{width}", "400").replace("{height}", "225"));

        let game_name = stream
            .and_then(|s| s["game_name"].as_str())
            .map(str::to_string);

        // Follower counts are independent of stream status.
        // A failure here must not prevent live detection or overwrite
        // an existing follower count.
        let followers = match self
            .helix_get(
                "channels/followers",
                &[("broadcaster_id", user_id.as_str())],
            )
            .await
        {
            Ok(response) => match response.json::<serde_json::Value>().await {
                Ok(json) => json["total"].as_u64(),
                Err(error) => {
                    eprintln!("[CreatorStats] Twitch follower response error: {error}");
                    None
                }
            },
            Err(error) => {
                eprintln!("[CreatorStats] Twitch follower request failed: {error}");
                None
            }
        };

        Ok(TwitchStats {
            user_id,
            followers,
            is_live,
            viewers,
            title,
            thumbnail_url,
            game_name,
        })
    }
}

pub async fn get_youtube_subscribers(http: &Client, channel_id: &str) -> ApiResult<Option<u64>> {
    let api_key = match std::env::var("YOUTUBE_API_KEY") {
        Ok(key) if !key.trim().is_empty() => key,
        _ => return Ok(None),
    };

    let response: serde_json::Value = http
        .get("https://www.googleapis.com/youtube/v3/channels")
        .query(&[
            ("part", "statistics"),
            ("id", channel_id),
            ("key", api_key.as_str()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let subscribers = response["items"][0]["statistics"]["subscriberCount"]
        .as_str()
        .and_then(|value| value.parse::<u64>().ok());

    Ok(subscribers)
}

pub async fn get_discord_members(http: &Client, invite_code: &str) -> ApiResult<Option<u64>> {
    let code = invite_code
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(invite_code)
        .split('?')
        .next()
        .unwrap_or(invite_code);

    let response: serde_json::Value = http
        .get(format!("https://discord.com/api/v10/invites/{code}"))
        .query(&[("with_counts", "true")])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    Ok(response["approximate_member_count"].as_u64())
}
