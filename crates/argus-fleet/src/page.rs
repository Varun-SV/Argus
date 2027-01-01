//! The web page for watching. Only this PC can open it, and only with its link.

use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use hyper::body::Incoming;
use hyper::header::{
    ALLOW, CONTENT_SECURITY_POLICY, COOKIE, HOST, HeaderValue, LOCATION, REFERRER_POLICY,
    SET_COOKIE,
};
use hyper::{Method, Request, StatusCode};
use serde_json::{Value, json};

use crate::center::folder_of;
use crate::error::FleetError;
use crate::files;
use crate::identity::{encode, random};
use crate::refusal::Refusal;
use crate::server::{Answer, Handler, Server, reply, reply_json};
use crate::view::Observer;

const HTML: &str = "text/html; charset=utf-8";
const SCRIPT: &str = "text/javascript; charset=utf-8";
const STYLE: &str = "text/css; charset=utf-8";
const PLAIN: &str = "text/plain; charset=utf-8";

/// The page loads nothing from elsewhere, and no other page can show it or send forms.
const RULES: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
                     img-src 'self' blob:; connect-src 'self'; base-uri 'none'; \
                     form-action 'none'; frame-ancestors 'none'";

/// The page for watching, until it is stopped.
#[derive(Debug)]
pub struct Page {
    server: Server,
    token: String,
    /// A file that leads to the page.
    link: PathBuf,
}

struct Show {
    observer: Observer,
    token: String,
    /// Two pages on one PC have different ones.
    cookie: String,
}

impl Page {
    /// Show what the Control Center below the folder of a Fleet has. Call it inside a tokio
    /// runtime.
    ///
    /// # Errors
    /// The page can't be opened to browsers.
    pub fn start(root: &Path) -> Result<Self, FleetError> {
        let wrong = |error| FleetError::here(format!("The page can't be shown: {error}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(wrong)?;
        let port = listener.local_addr().map_err(wrong)?.port();
        let token = encode(&random::<32>()?);
        let show = Show {
            observer: Observer::new(root),
            token: token.clone(),
            cookie: format!("argus_fleet_{port}"),
        };
        let page = Self {
            server: Server::start(listener, None, Arc::new(show)).map_err(wrong)?,
            token,
            link: folder_of(root).join("open.html"),
        };
        let link = page.url();
        let html = format!(
            "<!doctype html><meta charset=\"utf-8\"><title>Argus</title>\
             <meta name=\"referrer\" content=\"no-referrer\">\
             <meta http-equiv=\"refresh\" content=\"0;url={link}\"><a href=\"{link}\">Argus</a>"
        );
        files::write(&page.link, html.as_bytes()).map_err(wrong)?;
        Ok(page)
    }

    /// The link to the page. Who has it, and uses this PC, can watch.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}/?token={}", self.server.address, self.token)
    }

    /// A file that leads to the page. Only this user can read it, while the arguments of a
    /// program that opens a link are for all on this PC to see.
    #[must_use]
    pub fn link(&self) -> &Path {
        &self.link
    }

    /// Stop showing it.
    pub async fn stop(self) {
        let _ = files::remove(&self.link);
        self.server.stop().await;
    }
}

fn header(answer: &mut Answer, name: hyper::header::HeaderName, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        answer.headers_mut().insert(name, value);
    }
}

fn missing() -> Answer {
    reply_json(StatusCode::NOT_FOUND, &json!({ "error": "Not found." }))
}

/// The value of a name in `a=1&b=2` or `a=1; b=2`.
fn value_of<'a>(text: &'a str, separator: char, name: &str) -> Option<&'a str> {
    let mut parts = text
        .split(separator)
        .filter_map(|part| part.trim().split_once('='));
    parts.find(|(key, _)| *key == name).map(|(_, value)| value)
}

impl Show {
    fn is_token(&self, text: Option<&str>) -> bool {
        let text = text.unwrap_or_default().as_bytes();
        verify_slices_are_equal(text, self.token.as_bytes()).is_ok()
    }

    fn take(&self, request: &Request<Incoming>) -> Answer {
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            let text = "This view can only be read.";
            let mut answer = reply(StatusCode::METHOD_NOT_ALLOWED, PLAIN, text);
            header(&mut answer, ALLOW, "GET, HEAD");
            return answer;
        }
        let refuse = |status| {
            let text = "Open the link that Argus printed or opened when watching started.";
            reply(status, PLAIN, text)
        };
        let text = |name| {
            let value = request.headers().get(name);
            value
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
        };
        // A page on another site can give a name of its own the address of this PC. Only who
        // asked for this PC by number or as localhost is meant.
        let host = text(HOST).rsplit_once(':').map(|(host, _)| host);
        if !matches!(host, Some("127.0.0.1" | "localhost")) {
            return refuse(StatusCode::FORBIDDEN);
        }
        let query = request.uri().query().unwrap_or_default();
        if let Some(token) = value_of(query, '&', "token") {
            if !self.is_token(Some(token)) {
                return refuse(StatusCode::FORBIDDEN);
            }
            // The token leaves the address, where the history of the browser would keep it.
            let mut answer = reply(StatusCode::SEE_OTHER, PLAIN, "");
            header(&mut answer, LOCATION, "/");
            header(&mut answer, REFERRER_POLICY, "no-referrer");
            let cookie = format!(
                "{}={}; HttpOnly; SameSite=Strict; Path=/",
                self.cookie, self.token
            );
            header(&mut answer, SET_COOKIE, &cookie);
            return answer;
        }
        if !self.is_token(value_of(text(COOKIE), ';', &self.cookie)) {
            return refuse(StatusCode::UNAUTHORIZED);
        }
        let after = value_of(query, '&', "after").and_then(|after| after.parse().ok());
        self.show(request.uri().path(), after.unwrap_or_default())
            .unwrap_or_else(|_| {
                let problem = json!({ "error": "The list of PCs can't be read now." });
                reply_json(StatusCode::INTERNAL_SERVER_ERROR, &problem)
            })
    }

    fn show(&self, path: &str, after: u64) -> Result<Answer, Refusal> {
        fn json(value: Option<impl serde::Serialize>) -> Answer {
            value.map_or_else(missing, |value| {
                let value: Value = serde_json::to_value(value).unwrap_or_default();
                reply_json(StatusCode::OK, &value)
            })
        }

        let good = |kind, content: &'static str| reply(StatusCode::OK, kind, content);
        let parts: Vec<&str> = path.split('/').skip(1).collect();
        Ok(match parts[..] {
            [""] => {
                let mut answer = good(HTML, include_str!("../web/page.html"));
                header(&mut answer, CONTENT_SECURITY_POLICY, RULES);
                header(&mut answer, REFERRER_POLICY, "no-referrer");
                answer
            }
            ["page.js"] => good(SCRIPT, include_str!("../web/page.js")),
            ["view.js"] => good(SCRIPT, include_str!("../web/view.js")),
            ["page.css"] => good(STYLE, include_str!("../web/page.css")),
            ["favicon.ico"] => good("image/x-icon", ""),
            ["api", "fleet"] => json(Some(self.observer.overview()?)),
            ["api", "runs", run] => json(self.observer.run(run)?),
            ["api", "runs", run, "events"] => json(self.observer.events(run, after)?),
            ["api", "runs", run, "picture"] => self
                .observer
                .picture(run)?
                .map_or_else(missing, |jpeg| reply(StatusCode::OK, "image/jpeg", jpeg)),
            _ => missing(),
        })
    }
}

impl Handler for Show {
    async fn answer(self: Arc<Self>, request: Request<Incoming>) -> Answer {
        let answer = tokio::task::spawn_blocking(move || self.take(&request)).await;
        answer.unwrap_or_else(|_| {
            reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                PLAIN,
                "Something went wrong.",
            )
        })
    }
}
