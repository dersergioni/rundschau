//! What the sign-in is made of: passwords, tokens and the count of tries.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{LazyLock, Mutex};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

/// A password has at least this many characters, and at most this many bytes.
pub const PASSWORD_CHARS: usize = 8;
pub const PASSWORD_BYTES: usize = 1000;

/// An invitation holds for this many seconds.
pub const INVITATION_LASTS: i64 = 7 * 24 * 60 * 60;

/// After this many tries in a row without the right password, the one who
/// tries waits this many seconds for the next one.
const TRIES: u32 = 5;
const PAUSE: i64 = 15 * 60;

/// A password hash takes 19 MB and a moment of a processor, by design. At
/// most this many are made at once, whoever asks.
static TURNS: Semaphore = Semaphore::const_new(2);

/// A token that nobody can guess, for a device or an invitation to keep.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    hex(&bytes)
}

/// What the file keeps of a token: the token cannot be made from it.
pub fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the file keeps of a password.
pub async fn password_hash(password: String) -> String {
    slowly(move || hash(&password)).await
}

/// The hash of a password that nobody has.
static NOBODY: LazyLock<String> = LazyLock::new(|| hash(&new_token()));

/// Whether the password is the one with the hash. Without a hash, when
/// nobody has the name that was tried, the answer is no and takes as long.
pub async fn password_is(password: String, hash: Option<String>) -> bool {
    slowly(move || {
        let known = hash.is_some();
        let hash = hash.unwrap_or_else(|| NOBODY.clone());
        let right = PasswordHash::new(&hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok()
        });
        known && right
    })
    .await
}

fn hash(password: &str) -> String {
    Argon2::default()
        .hash_password(password.as_bytes())
        .expect("a password of any bytes has a hash")
        .to_string()
}

/// Runs the work in its turn, off the threads that serve requests. The turn
/// lasts as long as the work, also when the request is dropped meanwhile.
async fn slowly<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let turn = TURNS.acquire().await;
    tokio::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    })
    .await
    .expect("hashing does not panic")
}

/// Counts the tries of a password: for each name at the sign-in, and for
/// each reader who changes the password.
pub struct Tries<K>(Mutex<HashMap<K, (u32, i64)>>);

impl<K> Default for Tries<K> {
    fn default() -> Self {
        Tries(Mutex::default())
    }
}

impl<K: Eq + Hash> Tries<K> {
    /// Takes one try, when one is left.
    pub fn take(&self, who: K, now: i64) -> bool {
        let mut tries = self.0.lock().unwrap();
        tries.retain(|_, (_, last)| now - *last < PAUSE);
        let (count, last) = tries.entry(who).or_default();
        if *count >= TRIES {
            return false;
        }
        (*count, *last) = (*count + 1, now);
        true
    }

    /// The right password was given, and all the tries are there again.
    pub fn right(&self, who: &K) {
        self.0.lock().unwrap().remove(who);
    }
}

/// What to call a device in the list of the reader's devices, from what its
/// browser says about itself. An iPad says that it is a Mac.
pub fn device(user_agent: &str) -> String {
    let has = |marks: &[&str]| marks.iter().any(|mark| user_agent.contains(mark));
    let browser = if has(&["Firefox/", "FxiOS/"]) {
        "Firefox"
    } else if has(&["Edg/", "EdgiOS/", "EdgA/"]) {
        "Edge"
    } else if has(&["Chrome/", "CriOS/"]) {
        "Chrome"
    } else if has(&["Safari/"]) {
        "Safari"
    } else {
        "A browser"
    };
    let system = ["iPhone", "iPad", "Android", "Windows", "Linux"]
        .into_iter()
        .find(|system| has(&[system]))
        .or(has(&["Macintosh"]).then_some("Mac"));
    match system {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_password_is_known_by_its_hash() {
        let hash = password_hash("correct horse".into()).await;
        assert!(hash.starts_with("$argon2id$"));
        assert!(password_is("correct horse".into(), Some(hash.clone())).await);
        assert!(!password_is("correct horsf".into(), Some(hash)).await);
        assert!(!password_is("correct horse".into(), None).await);
        assert!(!password_is("x".into(), Some("not a hash".into())).await);
    }

    #[tokio::test]
    async fn a_request_that_is_dropped_keeps_its_turn_until_its_hash_is_made() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;
        static AT_WORK: AtomicU32 = AtomicU32::new(0);
        static MOST: AtomicU32 = AtomicU32::new(0);

        for _ in 0..6 {
            let request = tokio::spawn(slowly(|| {
                MOST.fetch_max(AT_WORK.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(300));
                AT_WORK.fetch_sub(1, Ordering::SeqCst);
            }));
            tokio::time::sleep(Duration::from_millis(20)).await;
            request.abort();
        }
        slowly(|| ()).await;
        assert!(MOST.load(Ordering::SeqCst) <= 2, "{MOST:?} at once");
    }

    #[test]
    fn tokens_differ_and_have_one_hash_each() {
        let (one, other) = (new_token(), new_token());
        assert_eq!(one.len(), 64);
        assert_ne!(one, other);
        assert_eq!(token_hash(&one), token_hash(&one));
        assert_ne!(token_hash(&one), token_hash(&other));
        assert_eq!(
            token_hash(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn five_tries_and_then_a_wait() {
        let tries = Tries::default();
        for _ in 0..TRIES {
            assert!(tries.take("ada", 0));
        }
        assert!(!tries.take("ada", 1));
        assert!(tries.take("ben", 1));
        assert!(!tries.take("ada", PAUSE - 1));
        assert!(tries.take("ada", PAUSE));

        tries.right(&"ada");
        for _ in 0..TRIES {
            assert!(tries.take("ada", PAUSE));
        }
    }

    #[test]
    fn a_device_is_called_by_its_browser_and_system() {
        let safari = "Mozilla/5.0 (iPhone; CPU iPhone OS 20_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/20.1 Mobile/15E148 Safari/604.1";
        let chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
        let firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";
        assert_eq!(device(safari), "Safari on iPhone");
        assert_eq!(device(chrome), "Chrome on Mac");
        assert_eq!(device(firefox), "Firefox on Linux");
        assert_eq!(device("curl/8.7.1"), "A browser");
    }
}
