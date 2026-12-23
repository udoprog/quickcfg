//! Requests over HTTP.

use crate::error::{Message, Result};
use because::Context as _;
use reqwest::{StatusCode, Url};
use std::io::Read;

/// The response to a request, its body not yet read.
pub struct Response {
    pub status: StatusCode,
    pub body: Box<dyn Read>,
}

/// Makes requests.
pub trait Http: Sync {
    /// Get what is at `url`, following redirects. A response is returned
    /// whatever its status.
    fn get(&self, url: &Url) -> Result<Response>;
}

/// Makes requests over the network.
pub struct Network;

impl Http for Network {
    fn get(&self, url: &Url) -> Result<Response> {
        let response = reqwest::blocking::get(url.clone())
            .with_context(|| Message::Downloading(url.to_string()))?;

        Ok(Response {
            status: response.status(),
            body: Box::new(response),
        })
    }
}
