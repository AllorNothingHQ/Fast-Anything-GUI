//! Sign-in, following the AoN Sign-In Spec through its Rust reference module.
//! One account. Its hash lives in `user.json`; sessions live in memory.

use aon_signin::{
    Limiter, SESSION_MAX_AGE, SetupCode, check_policy, hash_password, hash_token, limit_key,
    new_token, verify, verify_dummy,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

pub const COOKIE: &str = "fa_gui_session";

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct User {
    username: String,
    password_hash: String,
}

struct Session {
    since: Instant,
    /// The password hash at sign-in. A reset or change ends the session.
    hash: String,
}

pub enum Refused {
    /// Wrong name, password or setup code.
    Wrong,
    TooMany,
    /// A message for the user.
    Invalid(String),
}

pub struct Auth {
    file: PathBuf,
    username: String,
    setup: SetupCode,
    limiter: Limiter,
    sessions: Mutex<HashMap<String, Session>>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Auth {
    pub fn new(data: PathBuf, username: String, announce: impl Fn(&str) + Send + Sync + 'static) -> Self {
        let auth = Self {
            file: data.join("user.json"),
            username,
            setup: SetupCode::new(announce),
            limiter: Limiter::new(),
            sessions: Mutex::default(),
        };
        if !auth.claimed() {
            auth.setup.ensure();
        }
        auth
    }

    /// Read from storage each time, so `reset-password` in another process counts.
    fn user(&self) -> User {
        std::fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn claimed(&self) -> bool {
        !self.user().password_hash.is_empty()
    }

    pub fn username(&self) -> String {
        let stored = self.user().username;
        if stored.is_empty() { self.username.clone() } else { stored }
    }

    /// Print a setup code again if a reset cleared the password.
    pub fn ensure_code(&self) {
        if !self.claimed() {
            self.setup.ensure();
        }
    }

    fn save(&self, user: &User) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = self.file.with_extension("part");
        std::fs::write(&part, serde_json::to_vec(user)?)?;
        std::fs::rename(part, &self.file)
    }

    pub fn reset_password(&self) -> std::io::Result<()> {
        self.save(&User { username: self.username(), password_hash: String::new() })
    }

    fn start_session(&self, hash: String) -> String {
        let token = new_token("");
        let mut sessions = lock(&self.sessions);
        sessions.retain(|_, s| s.since.elapsed() < SESSION_MAX_AGE);
        sessions.insert(hash_token(&token), Session { since: Instant::now(), hash });
        token
    }

    /// The first login: the code from the log sets the password.
    pub fn claim(&self, client: &str, code: &str, password: &str) -> Result<String, Refused> {
        if self.claimed() {
            return Err(Refused::Invalid("A password is already set.".into()));
        }
        self.setup.ensure();
        let attempt = self
            .limiter
            .attempt(&limit_key(client, "(setup)"))
            .ok_or(Refused::TooMany)?;
        let reserved = self.setup.reserve(code).map_err(|_| Refused::Wrong)?;
        if let Err(problem) = check_policy(password) {
            attempt.give_back();
            return Err(Refused::Invalid(problem.to_string()));
        }
        let user = User { username: self.username(), password_hash: hash_password(password) };
        if let Err(error) = self.save(&user) {
            attempt.give_back();
            return Err(Refused::Invalid(format!("Cannot save the password: {error}")));
        }
        reserved.commit();
        self.limiter.success(&limit_key(client, "(setup)"));
        Ok(self.start_session(user.password_hash))
    }

    pub fn sign_in(&self, client: &str, username: &str, password: &str) -> Result<String, Refused> {
        let key = limit_key(client, username);
        self.limiter.attempt(&key).ok_or(Refused::TooMany)?;
        let user = self.user();
        if !username.eq_ignore_ascii_case(&user.username) || user.password_hash.is_empty() {
            verify_dummy(password);
            return Err(Refused::Wrong);
        }
        let checked = verify(password, &user.password_hash);
        if !checked.ok {
            return Err(Refused::Wrong);
        }
        self.limiter.success(&key);
        Ok(self.start_session(user.password_hash))
    }

    pub fn signed_in(&self, token: &str) -> bool {
        let hash = self.user().password_hash;
        !hash.is_empty()
            && lock(&self.sessions)
                .get(&hash_token(token))
                .is_some_and(|s| s.hash == hash && s.since.elapsed() < SESSION_MAX_AGE)
    }

    pub fn sign_out(&self, token: &str) {
        lock(&self.sessions).remove(&hash_token(token));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn auth(name: &str) -> (Auth, Arc<Mutex<String>>) {
        let dir = std::env::temp_dir().join(format!("fa-gui-auth-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let code = Arc::new(Mutex::new(String::new()));
        let seen = code.clone();
        let auth = Auth::new(dir, "aon0829".into(), move |c| *lock(&seen) = c.into());
        (auth, code)
    }

    #[test]
    fn first_login_needs_the_code_then_signs_in() {
        let (auth, code) = auth("claim");
        assert!(!auth.claimed());
        assert!(auth.claim("1.1.1.1", "wrong", "a long password here").is_err());
        let code = lock(&code).clone();
        assert!(auth.claim("1.1.1.1", &code, "short").is_err());
        let Ok(token) = auth.claim("1.1.1.1", &code, "a long password here") else {
            panic!("claim refused");
        };
        assert!(auth.signed_in(&token));
        assert!(auth.sign_in("1.1.1.1", "aon0829", "nope").is_err());
        assert!(auth.sign_in("1.1.1.1", "AON0829", "a long password here").is_ok());
        auth.reset_password().expect("reset");
        assert!(!auth.signed_in(&token), "a reset ends sessions");
    }

    #[test]
    fn blocks_after_ten_failures() {
        let (auth, _) = auth("limit");
        for _ in 0..10 {
            assert!(matches!(auth.sign_in("2.2.2.2", "x", "y"), Err(Refused::Wrong)));
        }
        assert!(matches!(auth.sign_in("2.2.2.2", "x", "y"), Err(Refused::TooMany)));
    }
}
