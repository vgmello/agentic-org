//! Deterministic test helpers for `org-github` and downstream integration suites.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::error::GitHubError;
use crate::http::{
    validate_request, AcceptHeader, GitHubHttpClient, GitHubHttpRequest, GitHubHttpResponse,
    HttpAuth, HttpMethod,
};

/// Recorded outbound HTTP call captured by [`FakeGitHubHttpClient`].
#[derive(Debug, Clone)]
pub struct RecordedGitHubCall {
    pub method: HttpMethod,
    pub url: String,
    pub bearer_token: Option<String>,
    pub accept: AcceptHeader,
    pub json_body: Option<String>,
}

struct StubRule {
    method: HttpMethod,
    url_contains: String,
    responses: VecDeque<Result<GitHubHttpResponse, GitHubError>>,
    sticky_last: bool,
}

/// Deterministic in-memory [`GitHubHttpClient`] test double.
#[derive(Default)]
pub struct FakeGitHubHttpClient {
    rules: Mutex<Vec<StubRule>>,
    recorded: Mutex<Vec<RecordedGitHubCall>>,
}

impl FakeGitHubHttpClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a sticky JSON response returned whenever `method` matches and `url` contains
    /// `url_contains`.
    pub fn on_json(
        &self,
        method: HttpMethod,
        url_contains: impl Into<String>,
        status: u16,
        body: impl Into<String>,
    ) {
        self.push_rule(
            method,
            url_contains,
            vec![Ok(GitHubHttpResponse::new(
                status,
                body.into().into_bytes(),
            ))],
            true,
        );
    }

    /// Registers a FIFO sequence of responses for repeated calls matching `(method, url_contains)`.
    pub fn on_sequence(
        &self,
        method: HttpMethod,
        url_contains: impl Into<String>,
        responses: Vec<Result<GitHubHttpResponse, GitHubError>>,
    ) {
        self.push_rule(method, url_contains, responses, false);
    }

    fn push_rule(
        &self,
        method: HttpMethod,
        url_contains: impl Into<String>,
        responses: Vec<Result<GitHubHttpResponse, GitHubError>>,
        sticky_last: bool,
    ) {
        let mut guard = self.rules.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(StubRule {
            method,
            url_contains: url_contains.into(),
            responses: responses.into(),
            sticky_last,
        });
    }

    /// Returns a snapshot of every outbound request issued through this client.
    pub fn calls(&self) -> Vec<RecordedGitHubCall> {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl GitHubHttpClient for FakeGitHubHttpClient {
    fn send(&self, req: &GitHubHttpRequest) -> Result<GitHubHttpResponse, GitHubError> {
        validate_request(req)?;
        let url = req.endpoint.full_url();
        let bearer_token = match &req.auth {
            HttpAuth::None => None,
            HttpAuth::Bearer(tok) => Some(tok.as_str().to_owned()),
        };
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(RecordedGitHubCall {
                method: req.method,
                url: url.clone(),
                bearer_token,
                accept: req.accept,
                json_body: req.json_body.as_ref().map(|b| b.as_str().to_owned()),
            });

        let mut rules = self.rules.lock().unwrap_or_else(|e| e.into_inner());
        let best_idx = rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.method == req.method && url.contains(&rule.url_contains))
            .max_by_key(|(_, rule)| rule.url_contains.len())
            .map(|(idx, _)| idx);
        if let Some(idx) = best_idx {
            let rule = &mut rules[idx];
            if rule.responses.len() > 1 || !rule.sticky_last {
                if let Some(next) = rule.responses.pop_front() {
                    return next;
                }
            } else if let Some(first) = rule.responses.front() {
                return first.clone();
            }
        }
        Err(GitHubError::NotFound)
    }
}
