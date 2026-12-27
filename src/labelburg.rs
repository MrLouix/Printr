//! Impression par Labelburg (https://github.com/DL6ER/labelburg), un serveur d'étiquettes qui pilote les
//! Brother QL. Printr lui envoie le ticket en image par son API HTTP ; il reste ainsi le seul programme
//! à parler à l'imprimante.
//!
//! Un ticket que Labelburg a accepté, ou a peut-être accepté, n'est jamais renvoyé : il sortirait deux
//! fois. `write` distingue donc trois échecs : une erreur ordinaire (rien n'est parti, la file de Printr
//! réessaiera), `Stalled` (accepté, pas encore sorti) et `Final` (ne pas renvoyer).

use std::io::Cursor;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use image::{GrayImage, ImageFormat};
use serde_json::Value;

use crate::i18n::t;
use crate::output::{Stalled, Status};

/// Rouleaux continus de 62 mm : noir, et noir et rouge (DK-22251).
const ROLLS: [&str; 2] = ["62", "62red"];
/// Début d'un ticket gardé dans la file : distingue ces images des octets ESC/POS.
const MAGIC: &[u8] = b"PRINTR-PNG1";
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const PRINT_TIMEOUT: Duration = Duration::from_secs(30);
/// Au-delà, un ticket accepté mais pas sorti passe en suspens.
const WAIT: Duration = Duration::from_secs(15);
/// Au-delà, on renonce à connaître le sort d'un ticket accepté.
const GIVE_UP: Duration = Duration::from_secs(24 * 3600);

/// Un échec définitif : le ticket a été refusé, a échoué chez Labelburg, ou est peut-être déjà sorti.
#[derive(Debug)]
pub struct Final(String);

impl std::fmt::Display for Final {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Final {}

fn unknown() -> String {
    t(
        "état inconnu : le ticket est peut-être sorti, vérifie avant de le réimprimer",
        "unknown outcome: the ticket may have come out, check before printing it again",
    )
    .to_owned()
}

/// Où en est un travail chez Labelburg.
#[derive(Debug, PartialEq)]
enum Progress {
    Waiting,
    Printed,
    Ended(String),
}

pub struct Labelburg {
    url: String,
    password: Option<String>,
    /// Dernier problème écrit dans le journal, pour ne pas le répéter toutes les dix secondes.
    problem: Mutex<String>,
    wait: Duration,
    /// Délai de réponse à l'envoi ; au-delà, on ne sait pas si le ticket a été pris.
    print_timeout: Duration,
}

impl Labelburg {
    /// D'après `PRINTR_LABELBURG` et `PRINTR_LABELBURG_PASSWORD`. Ces deux variables ne se règlent pas
    /// depuis l'appli : changer l'adresse y suffirait à se faire envoyer le mot de passe.
    pub fn from_env() -> Result<Option<Self>> {
        let env = |name| std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        env("PRINTR_LABELBURG").map(|url| Self::new(&url, env("PRINTR_LABELBURG_PASSWORD"))).transpose()
    }

    fn new(url: &str, password: Option<String>) -> Result<Self> {
        let url = url.trim_end_matches('/');
        let host = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"));
        if !host.is_some_and(|h| !h.is_empty() && !h.contains(['@', '?', '#', ' '])) {
            bail!(
                "{}",
                t(
                    "PRINTR_LABELBURG : adresse attendue comme http://192.168.1.10:8013 (mot de passe à part)",
                    "PRINTR_LABELBURG: expected an address like http://192.168.1.10:8013 (password set separately)",
                )
            );
        }
        Ok(Self { url: url.to_owned(), password, problem: Mutex::default(), wait: WAIT, print_timeout: PRINT_TIMEOUT })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn agent(timeout: Duration) -> ureq::Agent {
        // Sans redirection : le mot de passe ne va qu'à l'adresse réglée. Sans connexion réutilisée (un
        // client par appel) : une connexion morte ferait douter de l'envoi.
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .timeout_connect(Some(STATUS_TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .build()
            .into()
    }

    fn get(&self, path: &str) -> Result<(u16, Value)> {
        let mut request = Self::agent(STATUS_TIMEOUT).get(format!("{}/labeldesigner/api/{path}", self.url));
        if let Some(password) = &self.password {
            request = request.header("Authorization", format!("Bearer {password}"));
        }
        let mut response = request.call()?;
        let status = response.status().as_u16();
        Ok((status, response.body_mut().read_json().unwrap_or(Value::Null)))
    }

    /// L'état de l'imprimante vu par Labelburg.
    pub fn status(&self) -> Status {
        let (status, problem) = match self.get("printer_status") {
            Ok((200, answer)) => read_status(&answer),
            Ok((code, answer)) => (Status::Missing, refusal(code, &answer)),
            Err(e) => (Status::Missing, format!("{e:#}")),
        };
        let mut last = self.problem.lock().unwrap_or_else(|e| e.into_inner());
        if *last != problem {
            if !problem.is_empty() {
                eprintln!("Labelburg : {problem}");
            }
            *last = problem;
        }
        status
    }

    /// Le rouleau à annoncer : le noir et rouge s'il est posé, il s'imprime alors en noir.
    fn roll(&self) -> &'static str {
        let known = self.get("printer_status").ok().and_then(|(_, a)| a["label_size"].as_str().map(str::to_owned));
        if known.as_deref() == Some(ROLLS[1]) { ROLLS[1] } else { ROLLS[0] }
    }

    /// Envoie un ticket mis en page par `pack` et attend qu'il sorte.
    pub fn write(&self, bytes: &[u8], title: &str) -> Result<()> {
        let pages = unpack(bytes).ok_or_else(|| {
            Final(t("ticket préparé pour une autre imprimante", "ticket prepared for another printer").to_owned())
        })?;
        let title = format!("{title} – Printr");
        // Tel quel, au point près : sans marges à zéro, Labelburg réduirait l'image et son tramage.
        let fields = [
            ("print_type", "image"),
            ("label_size", self.roll()),
            ("image_mode", "black_and_white"),
            ("image_fit", "1"),
            ("image_crop", "0"),
            ("margin_left", "0"),
            ("margin_right", "0"),
            ("margin_top", "0"),
            ("margin_bottom", "0"),
            ("title", title.as_str()),
        ];
        let boundary = format!("printr-{}", crate::store::new_id(16));
        let mut request = Self::agent(self.print_timeout)
            .post(format!("{}/labeldesigner/api/print", self.url))
            .header("Content-Type", format!("multipart/form-data; boundary={boundary}"));
        if let Some(password) = &self.password {
            request = request.header("Authorization", format!("Bearer {password}"));
        }
        let mut response = match request.send(&multipart(&boundary, &fields, &pages)[..]) {
            Ok(response) => response,
            Err(e) if never_sent(&e) => {
                return Err(e)
                    .with_context(|| tr!("Labelburg injoignable ({})", "cannot reach Labelburg ({})", self.url));
            }
            Err(_) => return Err(Final(unknown()).into()),
        };
        let code = response.status().as_u16();
        let answer: Value = response.body_mut().read_json().unwrap_or(Value::Null);
        let job = match accepted(code, &answer) {
            Ok(job) => job,
            // Rien n'est parti, et un nouvel essai peut réussir : mot de passe corrigé, file moins pleine.
            Err(Refused::Retry) => bail!("Labelburg : {}", refusal(code, &answer)),
            Err(Refused::Rejected) => return Err(Final(format!("Labelburg : {}", refusal(code, &answer))).into()),
            Err(Refused::Unknown) => return Err(Final(unknown()).into()),
        };
        self.follow(job)
    }

    /// Suit un ticket accepté dans un fil à part ; pas sorti au bout de `wait`, il passe en suspens.
    fn follow(&self, job: String) -> Result<()> {
        let client = Self {
            url: self.url.clone(),
            password: self.password.clone(),
            problem: Mutex::default(),
            wait: self.wait,
            print_timeout: self.print_timeout,
        };
        let (done, outcome) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let start = Instant::now();
            let result = loop {
                // Labelburg injoignable : le ticket est toujours chez lui, on redemandera.
                if let Ok((code, answer)) = client.get(&format!("queue/{job}")) {
                    match progress(code, &answer) {
                        Progress::Waiting => {}
                        Progress::Printed => break Ok(()),
                        Progress::Ended(reason) => break Err(std::io::Error::other(reason)),
                    }
                }
                if start.elapsed() > GIVE_UP {
                    break Err(std::io::Error::other(unknown()));
                }
                std::thread::sleep(if start.elapsed() < client.wait {
                    Duration::from_millis(300)
                } else {
                    STATUS_TIMEOUT
                });
            };
            let _ = done.send(result);
        });
        match outcome.recv_timeout(self.wait) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(Final(e.to_string()).into()),
            Err(_) => Err(Stalled::new(outcome).into()),
        }
    }
}

/// La demande n'a pas quitté Printr : la connexion elle-même a échoué.
fn never_sent(e: &ureq::Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, HostUnreachable, NetworkUnreachable};
    match e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => true,
        ureq::Error::Io(e) => matches!(e.kind(), ConnectionRefused | HostUnreachable | NetworkUnreachable),
        _ => false,
    }
}

#[derive(Debug, PartialEq)]
enum Refused {
    Retry,
    Rejected,
    Unknown,
}

/// Le travail créé, ou ce qu'il faut penser d'une autre réponse. Seul un refus explicite de Labelburg
/// prouve que rien ne sortira ; une erreur d'un serveur intermédiaire (502, 504) laisse un doute.
fn accepted(code: u16, answer: &Value) -> Result<String, Refused> {
    match code {
        200..=299 => match (answer["success"].as_bool(), answer["job"].as_str()) {
            // L'identifiant finit dans une adresse : rien d'autre que des lettres, chiffres et tirets.
            (Some(true), Some(job)) if job.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => Ok(job.to_owned()),
            (Some(false), _) => Err(Refused::Rejected),
            _ => Err(Refused::Unknown),
        },
        401 | 403 | 404 | 429 => Err(Refused::Retry),
        300..=499 => Err(Refused::Rejected),
        _ if answer["success"].as_bool() == Some(false) => Err(Refused::Retry),
        _ => Err(Refused::Unknown),
    }
}

/// La raison d'un refus, telle que Labelburg la donne.
fn refusal(code: u16, answer: &Value) -> String {
    match code {
        401 => {
            t("mot de passe refusé (PRINTR_LABELBURG_PASSWORD)", "wrong password (PRINTR_LABELBURG_PASSWORD)").into()
        }
        _ => match answer["message"].as_str().or(answer["error"].as_str()) {
            Some(message) if !message.is_empty() => message.chars().take(300).collect(),
            _ => tr!("réponse {code}", "answer {code}"),
        },
    }
}

fn progress(code: u16, answer: &Value) -> Progress {
    if code == 404 {
        return Progress::Ended(unknown());
    }
    let message = answer["message"].as_str().filter(|m| !m.is_empty());
    match answer["state"].as_str() {
        Some("printed") => Progress::Printed,
        Some("failed") => Progress::Ended(format!("Labelburg : {}", message.unwrap_or(t("échec", "failed")))),
        Some("removed") => {
            Progress::Ended(t("retiré de la file de Labelburg", "removed from Labelburg's queue").into())
        }
        Some("unknown") => Progress::Ended(unknown()),
        _ => Progress::Waiting,
    }
}

/// L'état de l'imprimante, et ce qu'il faut en dire dans le journal.
fn read_status(answer: &Value) -> (Status, String) {
    let errors: Vec<&str> = answer["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !errors.is_empty() {
        let text = errors.join(" · ");
        let lower = text.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        let status = if has(&["cover"]) {
            Status::CoverOpen
        } else if has(&["no media", "end of media", "no labels", "used up", "cannot be fed"]) {
            Status::PaperOut
        } else {
            Status::Missing
        };
        return (status, text);
    }
    // Taille signalée par l'imprimante ou réglée à la main dans Labelburg ; supposée, elle ne prouve rien.
    match answer["label_size"].as_str() {
        Some(size) if answer["label_size_assumed"].as_bool() == Some(false) && !ROLLS.contains(&size) => {
            (Status::WrongRoll, tr!("rouleau {size} posé", "roll {size} loaded"))
        }
        _ => (Status::Ready, String::new()),
    }
}

/// Les pages d'un ticket en un seul bloc d'octets, pour la file d'attente.
pub fn pack(pages: &[GrayImage]) -> Result<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    for page in pages {
        let mut png = Cursor::new(Vec::new());
        page.write_to(&mut png, ImageFormat::Png)?;
        let png = png.into_inner();
        out.extend(u32::try_from(png.len())?.to_le_bytes());
        out.extend(png);
    }
    Ok(out)
}

fn unpack(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let mut rest = bytes.strip_prefix(MAGIC)?;
    let mut pages = Vec::new();
    while !rest.is_empty() {
        let (len, after) = rest.split_first_chunk::<4>()?;
        let (page, after) = after.split_at_checked(u32::from_le_bytes(*len) as usize)?;
        pages.push(page);
        rest = after;
    }
    (!pages.is_empty()).then_some(pages)
}

fn multipart(boundary: &str, fields: &[(&str, &str)], pages: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in fields {
        let part = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n");
        body.extend(part.as_bytes());
    }
    for page in pages {
        let head = "Content-Disposition: form-data; name=\"image\"; filename=\"ticket.png\"\r\nContent-Type: image/png";
        body.extend(format!("--{boundary}\r\n{head}\r\n\r\n").as_bytes());
        body.extend(*page);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;
    use tiny_http::{Response, Server};

    use super::*;

    fn ticket() -> Vec<u8> {
        pack(&[GrayImage::new(696, 20), GrayImage::new(696, 30)]).unwrap()
    }

    /// Un faux Labelburg : `answer` donne le code et le corps selon l'adresse et le nombre d'appels à
    /// cette adresse ; un code 0 coupe la connexion sans répondre. Rend aussi le compte des impressions.
    fn fake(answer: impl Fn(&str, usize) -> (u16, Value) + Send + 'static) -> (Labelburg, Arc<AtomicUsize>) {
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr());
        let prints = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&prints);
        std::thread::spawn(move || {
            let mut calls = std::collections::HashMap::new();
            for mut request in server.incoming_requests() {
                let path = request.url().trim_start_matches("/labeldesigner/api/").to_owned();
                let mut body = Vec::new();
                request.as_reader().read_to_end(&mut body).unwrap();
                if path == "print" {
                    count.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(body.windows(10).filter(|w| w == b"ticket.png").count(), 2);
                }
                let n = calls.entry(path.clone()).or_insert(0);
                *n += 1;
                let (code, body) = answer(&path, *n);
                if code == 0 {
                    drop(request.into_writer());
                } else {
                    let _ = request.respond(Response::from_string(body.to_string()).with_status_code(code));
                }
            }
        });
        let mut client = Labelburg::new(&url, Some("secret".into())).unwrap();
        client.wait = Duration::from_millis(900);
        client.print_timeout = Duration::from_secs(2);
        (client, prints)
    }

    fn queued() -> (u16, Value) {
        (200, json!({ "success": true, "queued": true, "job": "abc123", "state": "waiting" }))
    }

    #[test]
    fn printed_only_once_labelburg_says_so() {
        let (client, prints) = fake(|path, n| match path {
            "print" => queued(),
            "queue/abc123" if n < 3 => (200, json!({ "state": "printing" })),
            "queue/abc123" => (200, json!({ "state": "printed" })),
            _ => (200, json!({ "label_size": "62" })),
        });
        client.write(&ticket(), "Test").unwrap();
        assert_eq!(prints.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn accepted_but_waiting_is_stalled_then_settles() {
        let (client, prints) = fake(|path, n| match path {
            "print" => queued(),
            "queue/abc123" if n < 5 => (200, json!({ "state": "waiting" })),
            "queue/abc123" => (200, json!({ "state": "printed" })),
            _ => (200, json!({})),
        });
        let error = client.write(&ticket(), "Test").unwrap_err();
        let done = error.downcast_ref::<Stalled>().expect("en suspens").take().unwrap();
        assert!(done.recv_timeout(Duration::from_secs(15)).unwrap().is_ok());
        assert_eq!(prints.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failure_after_acceptance_is_final_and_says_why() {
        let (client, _) = fake(|path, _| match path {
            "print" => queued(),
            "queue/abc123" => (200, json!({ "state": "failed", "message": "The cover is open" })),
            _ => (200, json!({})),
        });
        let error = client.write(&ticket(), "Test").unwrap_err();
        assert!(error.is::<Final>() && error.to_string().contains("The cover is open"), "{error}");
    }

    #[test]
    fn lost_answer_is_final_not_retried() {
        let (client, prints) = fake(|path, _| if path == "print" { (0, Value::Null) } else { (200, json!({})) });
        let error = client.write(&ticket(), "Test").unwrap_err();
        assert!(error.is::<Final>(), "{error}");
        assert_eq!(error.to_string(), unknown());
        assert_eq!(prints.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unreachable_labelburg_can_be_retried() {
        // Un port libre que personne n'écoute.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let client = Labelburg::new(&format!("http://127.0.0.1:{port}"), None).unwrap();
        assert_eq!(client.status(), Status::Missing);
        let error = client.write(&ticket(), "Test").unwrap_err();
        assert!(!error.is::<Final>() && !error.is::<Stalled>(), "{error}");
    }

    #[test]
    fn refusals_are_sorted() {
        let no = json!({ "success": false, "message": "non" });
        assert_eq!(accepted(401, &no), Err(Refused::Retry));
        assert_eq!(accepted(503, &no), Err(Refused::Retry));
        assert_eq!(accepted(400, &no), Err(Refused::Rejected));
        assert_eq!(accepted(502, &Value::Null), Err(Refused::Unknown));
        assert_eq!(accepted(200, &Value::Null), Err(Refused::Unknown));
        assert_eq!(accepted(200, &json!({ "success": true, "job": "../x" })), Err(Refused::Unknown));
        assert_eq!(accepted(200, &queued().1), Ok("abc123".to_owned()));
        assert_eq!(progress(404, &Value::Null), Progress::Ended(unknown()));
        assert_eq!(progress(500, &Value::Null), Progress::Waiting);
    }

    #[test]
    fn status_reads_errors_and_roll() {
        let status = |answer: Value| read_status(&answer).0;
        assert_eq!(status(json!({ "errors": [], "label_size": "62", "label_size_assumed": true })), Status::Ready);
        assert_eq!(status(json!({ "label_size": "62red", "label_size_assumed": false })), Status::Ready);
        assert_eq!(status(json!({ "label_size": "62x29", "label_size_assumed": false })), Status::WrongRoll);
        // Supposée faute de réponse de l'imprimante : on n'en conclut rien.
        assert_eq!(status(json!({ "label_size": "62x29", "label_size_assumed": true })), Status::Ready);
        assert_eq!(status(json!({ "errors": ["Cover opened while printing"] })), Status::CoverOpen);
        assert_eq!(status(json!({ "errors": ["No media when printing"] })), Status::PaperOut);
        assert_eq!(status(json!({ "errors": ["No compatible printer detected"] })), Status::Missing);
    }

    #[test]
    fn tickets_survive_the_queue() {
        let bytes = ticket();
        let pages = unpack(&bytes).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(image::load_from_memory(pages[1]).unwrap().height(), 30);
        assert!(unpack(b"\x1b@ESC/POS").is_none() && unpack(MAGIC).is_none());
        assert!(unpack(&bytes[..bytes.len() - 1]).is_none());
    }

    #[test]
    fn addresses_are_checked() {
        assert_eq!(Labelburg::new("http://labelburg:8013/", None).unwrap().url(), "http://labelburg:8013");
        for bad in ["labelburg:8013", "http://", "ftp://x", "http://user:secret@host:8013"] {
            assert!(Labelburg::new(bad, None).is_err(), "{bad}");
        }
    }
}
