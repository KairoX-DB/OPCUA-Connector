//! Sign-in to the connector's page: an admin, and a viewer who can only look.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use parking_lot::Mutex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

const TRIES: u32 = 5;
const LOCK: Duration = Duration::from_secs(15 * 60);
const SESSION: Duration = Duration::from_secs(12 * 3600);
pub const MIN_PASSWORD: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Viewer,
}

#[derive(Default)]
pub struct Auth {
    /// SHA-256 of the cookie, so memory never holds a usable one.
    sessions: Mutex<HashMap<[u8; 32], (Role, Instant)>>,
    tries: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

pub fn hash(password: &str) -> Result<String, String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!("Use at least {MIN_PASSWORD} characters for the password."));
    }
    if password.len() > 1000 {
        return Err("The password is too long.".into());
    }
    let salt = SaltString::encode_b64(&rand::random::<[u8; 16]>()).map_err(|e| e.to_string())?;
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| e.to_string())?.to_string())
}

pub fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Same length of time whether or not they match.
pub fn same(a: &str, b: &str) -> bool {
    Sha256::digest(a) == Sha256::digest(b)
}

fn key(token: &str) -> [u8; 32] {
    Sha256::digest(token).into()
}

impl Auth {
    /// An error while this address has to wait.
    pub fn allowed(&self, ip: IpAddr) -> Result<(), String> {
        let mut t = self.tries.lock();
        t.retain(|_, (_, at)| at.elapsed() < LOCK);
        match t.get(&ip) {
            Some((n, at)) if *n >= TRIES => {
                let min = (LOCK - at.elapsed()).as_secs() / 60 + 1;
                Err(format!("Too many wrong tries. Try again in {min} minutes."))
            }
            _ => Ok(()),
        }
    }

    pub fn failed(&self, ip: IpAddr) {
        let mut t = self.tries.lock();
        let e = t.entry(ip).or_insert((0, Instant::now()));
        *e = (e.0 + 1, Instant::now());
    }

    pub fn sign_in(&self, ip: IpAddr, role: Role) -> String {
        self.tries.lock().remove(&ip);
        let token: String = rand::random::<[u8; 32]>().iter().map(|b| format!("{b:02x}")).collect();
        let mut s = self.sessions.lock();
        s.retain(|_, (_, at)| at.elapsed() < SESSION);
        s.insert(key(&token), (role, Instant::now()));
        token
    }

    pub fn role(&self, token: &str) -> Option<Role> {
        self.sessions.lock().get(&key(token)).filter(|(_, at)| at.elapsed() < SESSION).map(|(r, _)| *r)
    }

    pub fn sign_out(&self, token: &str) {
        self.sessions.lock().remove(&key(token));
    }

    /// After a password change everybody with that role signs in again.
    pub fn sign_out_all(&self, role: Role) {
        self.sessions.lock().retain(|_, (r, _)| *r != role);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_sessions_and_lockout() {
        let h = hash("correct horse").unwrap();
        assert!(verify("correct horse", &h) && !verify("wrong horse", &h));
        assert!(hash("short").is_err());
        let (a, ip) = (Auth::default(), IpAddr::from([10, 0, 0, 1]));
        let t = a.sign_in(ip, Role::Viewer);
        assert_eq!((a.role(&t), a.role("x")), (Some(Role::Viewer), None));
        a.sign_out(&t);
        assert_eq!(a.role(&t), None);
        for _ in 0..TRIES {
            assert!(a.allowed(ip).is_ok());
            a.failed(ip);
        }
        assert!(a.allowed(ip).is_err());
        assert!(a.allowed(IpAddr::from([10, 0, 0, 2])).is_ok());
    }
}
