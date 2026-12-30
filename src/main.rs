use std::{sync::Arc, time::Duration};

use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, JsonObject},
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
};
use serde::Deserialize;

/// Thin MCP client over the Disease API, which needs no credentials.
/// The URL may be empty so the server still starts and lists tools (e.g. for
/// Glama introspection); tool calls then fail with a configuration error.
#[derive(Clone)]
struct Disease {
    http: reqwest::Client,
    base_url: String,
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CountriesArgs {
    /// Full disease name exactly as listed by disease_list_diseases, case-insensitive (e.g. "Mpox"); partial names return nothing.
    disease: String,
    /// Source to report, exactly as listed in the disease's `sources` by disease_list_diseases (e.g. "WHO"). Each source is its own series: never add two sources' figures together.
    source: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeasuresArgs {
    /// Full disease name exactly as listed by disease_list_diseases, case-insensitive (e.g. "Mpox"); partial names return nothing.
    disease: String,
    /// Source to report, exactly as listed in the disease's `sources` by disease_list_diseases (e.g. "WHO"). Each source is its own series: never add two sources' figures together.
    source: String,
    /// Inclusive start date, YYYY-MM-DD (e.g. "2024-01-01").
    since: String,
    /// Inclusive end date, YYYY-MM-DD (e.g. "2024-01-31"); must not be before `since`.
    until: String,
    /// Optional country name from disease_list_countries, case-insensitive (e.g. "France"); omit for all countries.
    country: Option<String>,
}

/// Arguments of a tool that takes none. The schema only advertises that; parsing into
/// this type is what rejects unknown arguments.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[tool_router]
impl Disease {
    fn new(base_url: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .expect("HTTP client builds"),
            base_url: base_url.trim_end_matches('/').to_owned(),
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        name = "disease_list_diseases",
        title = "List diseases",
        description = "List the diseases that have case and death data (sources: OWID, WHO, \
                       WHO GHO, FluNet, OpenDengue, NCDC, INSP). Returns JSON with, per \
                       disease: full name, group, affected population, sources and first/last \
                       observation dates. Call this first: the other tools need the full \
                       disease name and one of its `sources` from here (partial names return \
                       nothing), and the dates \
                       bound what disease_get_measures can return. Read-only, no arguments.",
        input_schema = no_params(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn list_diseases(&self, _: Parameters<NoArgs>) -> CallToolResult {
        self.get("/api/measures/diseases", &[]).await
    }

    #[tool(
        name = "disease_list_countries",
        title = "List countries for a disease",
        description = "List the countries one source covers for one disease. Pick `source` from \
                       the disease's `sources` in disease_list_diseases. Returns \
                       JSON with the names to pass as `country` to disease_get_measures. Use \
                       it to check a country is covered or to get its exact spelling. Read-only.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn list_countries(&self, Parameters(args): Parameters<CountriesArgs>) -> CallToolResult {
        if args.disease.trim().is_empty() {
            return empty_disease();
        }
        if args.source.trim().is_empty() {
            return empty_source();
        }
        self.get(
            "/api/measures/countries",
            &[("disease", &args.disease), ("source", &args.source)],
        )
        .await
    }

    #[tool(
        name = "disease_get_measures",
        title = "Get case and death counts",
        description = "Get case and death counts for one disease from one source over a date \
                       range, per country. Pick `source` from the disease's `sources` in \
                       disease_list_diseases; to compare sources, call once per source and \
                       report each separately: never add two sources' figures together, as \
                       they count the same cases differently. Returns JSON `items` (newest first) with new and cumulative \
                       counts per date, each naming its `disease`, `source`, `url` and \
                       `license`, plus a `truncated` flag. Cite `source` and `url` with every \
                       figure you report. When `newCasesDerived` or `newDeathsDerived` is true, \
                       describe that figure as calculated from running totals, not as published \
                       by the source. When `truncated` is true the oldest rows were left out: \
                       narrow the date range or set `country` and call again. Pass the full \
                       disease name from disease_list_diseases: partial names return nothing. \
                       Reporting frequency varies by disease and source, so do not assume one \
                       record per day or read a missing date as zero. Get country names from \
                       disease_list_countries. Responses can be very large and the API is \
                       rate-limited: keep ranges narrow (weeks, not years) and set `country` \
                       when possible. Read-only.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn get_measures(&self, Parameters(args): Parameters<MeasuresArgs>) -> CallToolResult {
        if args.disease.trim().is_empty() {
            return empty_disease();
        }
        if args.source.trim().is_empty() {
            return empty_source();
        }
        if args.country.as_deref().is_some_and(|c| c.trim().is_empty()) {
            return tool_error(
                "`country` is empty: omit it for all countries, or pass a name from \
                 disease_list_countries"
                    .into(),
            );
        }
        for (name, value) in [("since", &args.since), ("until", &args.until)] {
            if !is_date(value) {
                return tool_error(format!(
                    "invalid `{name}` {value:?}: expected a date as YYYY-MM-DD, e.g. \"2024-01-31\""
                ));
            }
        }
        // YYYY-MM-DD strings order like the dates they spell.
        if args.since > args.until {
            return tool_error(format!(
                "`since` ({}) is after `until` ({}): swap them or widen the range",
                args.since, args.until
            ));
        }
        let mut query = vec![
            ("disease", args.disease.as_str()),
            ("source", args.source.as_str()),
            ("since", args.since.as_str()),
            ("until", args.until.as_str()),
        ];
        if let Some(country) = &args.country {
            query.push(("country", country));
        }
        self.get("/api/measures", &query).await
    }
}

impl Disease {
    /// GETs `path` and maps the outcome to a tool result: the JSON body as text on
    /// success, a tool error carrying the status and API message otherwise.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> CallToolResult {
        if self.base_url.trim().is_empty() {
            return tool_error(
                "disease-mcp is not configured: set DISEASE_API_URL in the server environment."
                    .into(),
            );
        }
        let response = self
            .http
            .get(format!("{}{path}", self.base_url))
            .query(query)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(e) => return tool_error(format!("request to Disease API failed: {e}")),
        };
        let status = response.status();
        let body = match response.text().await {
            Ok(body) => body,
            Err(e) => return tool_error(format!("reading Disease API response failed: {e}")),
        };
        if status.is_success() {
            return CallToolResult::success(vec![ContentBlock::text(body)]);
        }
        let message = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or(body);
        let hint = match status {
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::NOT_FOUND => {
                " (check the full disease name with disease_list_diseases and the country with \
                 disease_list_countries)"
            }
            reqwest::StatusCode::TOO_MANY_REQUESTS => {
                " (rate-limited: wait, then narrow the request)"
            }
            _ => "",
        };
        tool_error(format!("Disease API returned {status}: {message}{hint}"))
    }
}

/// Input schema for tools without arguments: an object that accepts no properties.
fn no_params() -> Arc<JsonObject> {
    let serde_json::Value::Object(schema) =
        serde_json::json!({"type": "object", "additionalProperties": false})
    else {
        unreachable!()
    };
    Arc::new(schema)
}

/// Shape check only (YYYY-MM-DD digits); the API judges whether the date exists.
fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
}

fn empty_disease() -> CallToolResult {
    tool_error("`disease` is empty: pass a full disease name from disease_list_diseases".into())
}

fn empty_source() -> CallToolResult {
    tool_error(
        "`source` is empty: pass one of the disease's `sources` from disease_list_diseases".into(),
    )
}

fn tool_error(message: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

#[tool_handler(
    router = self.tool_router,
    name = "disease-mcp",
    instructions = "Disease case and death data from the Disease API (sources: OWID, WHO, \
                    WHO GHO, FluNet, OpenDengue, NCDC, INSP), per disease and country, at a \
                    frequency that varies by disease and source. Every figure names its \
                    source, URL and licence: cite them, and call a figure calculated when \
                    its Derived flag is true. Start with disease_list_diseases for full \
                    disease names, their sources and date coverage. Every query names one \
                    source; never add two sources' figures together. All tools are read-only and need no \
                    credentials; the API URL comes from DISEASE_API_URL."
)]
impl ServerHandler for Disease {}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

#[tokio::main]
async fn main() {
    // shortcut: OUTBREAKS_API_URL is the pre-rename name, drop it in the next major release.
    let url = Some(env("DISEASE_API_URL"))
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| env("OUTBREAKS_API_URL"));
    let server = Disease::new(&url);
    // stdout is the MCP channel: diagnostics go to stderr only.
    let result = match server.serve(stdio()).await {
        Ok(service) => service.waiting().await.map(drop).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = result {
        eprintln!("disease-mcp: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path, query_param},
    };

    use super::*;

    fn text(result: &CallToolResult) -> &str {
        result.content[0]
            .as_text()
            .expect("text content")
            .text
            .as_str()
    }

    #[tokio::test]
    async fn get_measures_sends_the_query_without_credentials() {
        let api = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/measures"))
            .and(query_param("disease", "Mpox"))
            .and(query_param("source", "WHO"))
            .and(query_param("since", "2024-01-01"))
            .and(query_param("until", "2024-01-31"))
            .and(query_param("country", "France"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(r#"{"items":[],"truncated":false}"#),
            )
            .expect(1)
            .mount(&api)
            .await;
        let server = Disease::new(&api.uri());

        let result = server
            .get_measures(Parameters(MeasuresArgs {
                disease: "Mpox".into(),
                source: "WHO".into(),
                since: "2024-01-01".into(),
                until: "2024-01-31".into(),
                country: Some("France".into()),
            }))
            .await;

        assert_eq!(result.is_error, Some(false));
        assert_eq!(text(&result), r#"{"items":[],"truncated":false}"#);
        let requests = api.received_requests().await.expect("recording is on");
        assert!(!requests[0].headers.contains_key("authorization"));
        assert!(!requests[0].headers.contains_key("x-app-id"));
    }

    #[tokio::test]
    async fn list_countries_sends_the_source() {
        let api = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/measures/countries"))
            .and(query_param("disease", "Measles"))
            .and(query_param("source", "OWID"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"["France"]"#))
            .expect(1)
            .mount(&api)
            .await;
        let server = Disease::new(&api.uri());

        let result = server
            .list_countries(Parameters(CountriesArgs {
                disease: "Measles".into(),
                source: "OWID".into(),
            }))
            .await;

        assert_eq!(result.is_error, Some(false));
        assert_eq!(text(&result), r#"["France"]"#);
    }

    #[test]
    fn source_is_required() {
        for args in [
            serde_json::json!({"disease": "Mpox", "since": "2024-01-01", "until": "2024-01-31"}),
            serde_json::json!({"disease": "Mpox"}),
        ] {
            assert!(serde_json::from_value::<MeasuresArgs>(args.clone()).is_err());
            assert!(serde_json::from_value::<CountriesArgs>(args).is_err());
        }
    }

    #[test]
    fn tools_are_listed_in_stable_order_with_strict_empty_schema() {
        let server = Disease::new("");
        let tools = server.tool_router.list_all();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(
            names,
            [
                "disease_get_measures",
                "disease_list_countries",
                "disease_list_diseases"
            ]
        );
        assert_eq!(
            serde_json::Value::Object((*tools[2].input_schema).clone()),
            serde_json::json!({"type": "object", "additionalProperties": false})
        );
    }

    #[tokio::test]
    async fn invalid_dates_become_actionable_tool_errors() {
        let server = Disease::new("http://unused");
        let call = |since: &str, until: &str| {
            server.get_measures(Parameters(MeasuresArgs {
                disease: "Mpox".into(),
                source: "WHO".into(),
                since: since.into(),
                until: until.into(),
                country: None,
            }))
        };

        let result = call("01/02/2024", "2024-01-31").await;
        assert_eq!(result.is_error, Some(true));
        assert!(text(&result).contains("YYYY-MM-DD"), "{}", text(&result));

        let result = call("2024-02-01", "2024-01-31").await;
        assert_eq!(result.is_error, Some(true));
        assert!(text(&result).contains("after"), "{}", text(&result));
    }

    #[tokio::test]
    async fn empty_disease_or_country_is_rejected_with_guidance() {
        let server = Disease::new("http://unused");
        let measures = |disease: &str, source: &str, country: Option<&str>| {
            server.get_measures(Parameters(MeasuresArgs {
                disease: disease.into(),
                source: source.into(),
                since: "2024-01-01".into(),
                until: "2024-01-31".into(),
                country: country.map(Into::into),
            }))
        };

        let result = measures(" ", "WHO", None).await;
        assert!(text(&result).contains("`disease` is empty"));
        let result = measures("Mpox", " ", None).await;
        assert!(text(&result).contains("`source` is empty"));
        let result = measures("Mpox", "WHO", Some("")).await;
        assert!(text(&result).contains("`country` is empty"));
        let countries = |disease: &str, source: &str| {
            server.list_countries(Parameters(CountriesArgs {
                disease: disease.into(),
                source: source.into(),
            }))
        };
        let result = countries("", "WHO").await;
        assert!(text(&result).contains("`disease` is empty"));
        let result = countries("Mpox", "").await;
        assert!(text(&result).contains("`source` is empty"));
    }

    #[test]
    fn no_argument_tool_rejects_any_argument() {
        assert!(serde_json::from_value::<NoArgs>(serde_json::json!({})).is_ok());
        assert!(serde_json::from_value::<NoArgs>(serde_json::json!({"x": 1})).is_err());
    }

    #[test]
    fn misspelled_arguments_are_rejected() {
        let error = serde_json::from_value::<MeasuresArgs>(serde_json::json!({
            "disease": "Mpox", "source": "WHO", "since": "2024-01-01", "until": "2024-01-31",
            "contry": "France"
        }))
        .err()
        .expect("unknown field is an error")
        .to_string();
        assert!(
            error.contains("contry") && error.contains("`country`"),
            "{error}"
        );
        assert!(
            serde_json::from_value::<CountriesArgs>(
                serde_json::json!({"disease": "Mpox", "source": "WHO", "x": 1})
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn missing_config_becomes_tool_error() {
        let server = Disease::new(" ");

        let result = server.list_diseases(Parameters(NoArgs {})).await;

        assert_eq!(result.is_error, Some(true));
        let message = text(&result);
        assert!(message.contains("DISEASE_API_URL"), "{message}");
    }
}
