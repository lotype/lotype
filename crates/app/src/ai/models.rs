//! Dynamic `/models` listing from any OpenAI-compatible provider.

use std::time::Duration;

use serde_json::Value;

/// Fetches available model IDs from `GET {base_url}/models`.
pub async fn fetch_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("Base URL is required".to_owned());
    }
    let url = format!("{base}/models");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))?;
    let mut req = client.get(&url);
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Failed to reach {url}: {e}"))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read response: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "HTTP {status}: {}",
            body.chars().take(200).collect::<String>()
        ));
    }
    parse_models_json(&body)
}

/// Parses an OpenAI-compatible `GET /models` JSON body into sorted model IDs.
pub fn parse_models_json(body: &str) -> Result<Vec<String>, String> {
    let value: Value = serde_json::from_str(body).map_err(|e| format!("Invalid JSON: {e}"))?;
    let arr = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "Response missing 'data' array".to_owned())?;
    let mut models: Vec<String> = arr
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
        .filter(|id| !id.is_empty())
        .collect();
    models.sort();
    models.dedup();
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::parse_models_json;

    #[test]
    fn parses_and_sorts_openai_models() {
        let json = r#"{"data":[{"id":"gpt-4o"},{"id":"claude-3.5"},{"id":"gpt-4o"}]}"#;
        let models = parse_models_json(json).unwrap();
        assert_eq!(models, vec!["claude-3.5", "gpt-4o"]);
    }
}
