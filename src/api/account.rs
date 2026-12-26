//! The sign-in, the account of a reader and, for the owner, the readers.

use std::sync::Arc;

use axum::Json;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{AppendHeaders, IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::{Done, Error, Reply, Shared, bad, checked_name, name_of};
use crate::sign_in::{self, INVITATION_LASTS, PASSWORD_BYTES, PASSWORD_CHARS};
use crate::store::{self, Account, Arrival, Invited, MARK_LASTS, SESSION_LASTS, Session, name_key};
use crate::{App, NAME_CHARS, now};

/// The cookie in which a device keeps the token of its session.
const COOKIE: &str = "session";
/// The cookie in which it keeps its mark, by which it is known again when the
/// reader signs in there once more. The mark alone opens nothing.
const MARK_COOKIE: &str = "device";

/// Lets a request through when it comes with the token of a session, and
/// tells the handler whose session it is.
pub async fn signed_in(State(app): Shared, mut request: Request, next: Next) -> Response {
    let Some(token) = cookie_of(request.headers(), COOKIE) else {
        return not_signed_in();
    };
    let token_hash = sign_in::token_hash(&token);
    let now = now();
    let found = app
        .store
        .run(move |store| store.session(&token_hash, now))
        .await;
    match found {
        Ok(Some(session)) => {
            // What the device keeps lasts its full time again.
            let renewed = session.renewed.then(|| {
                let mark = mark_of(request.headers());
                let mark = mark.map(|mark| keep_mark(&app, request.headers(), &mark));
                [Some(keep(&app, &token)), mark]
            });
            request.extensions_mut().insert(session);
            let mut response = next.run(request).await;
            // A handler that sets the cookie itself, as the sign-out does,
            // has the last word.
            if !response.headers().contains_key(header::SET_COOKIE) {
                for cookie in renewed.into_iter().flatten().flatten() {
                    response.headers_mut().append(header::SET_COOKIE, cookie);
                }
            }
            response
        }
        Ok(None) => not_signed_in(),
        Err(e) => Error::from(e).into_response(),
    }
}

/// The session that `signed_in` found for the request.
impl FromRequestParts<Arc<App>> for Session {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &Arc<App>) -> Result<Session, Response> {
        let session = parts.extensions.get::<Session>().copied();
        session.ok_or_else(not_signed_in)
    }
}

fn not_signed_in() -> Response {
    Error(StatusCode::UNAUTHORIZED, "not signed in".into()).into_response()
}

/// What the cookie holds, when the request has it. A request may have several
/// Cookie headers, each with several cookies.
fn cookie_of(headers: &HeaderMap, name: &str) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(cookies) = value.to_str() else {
            continue;
        };
        for cookie in cookies.split(';') {
            if let Some(rest) = cookie.trim().strip_prefix(name)
                && let Some(held) = rest.strip_prefix('=')
            {
                return Some(held.to_string());
            }
        }
    }
    None
}

/// The mark that the device of the request keeps.
fn mark_of(headers: &HeaderMap) -> Option<String> {
    cookie_of(headers, MARK_COOKIE).filter(|mark| sign_in::is_token(mark))
}

/// Tells the device to keep the token for as long as a session lasts.
fn keep(app: &App, token: &str) -> HeaderValue {
    cookie(app, COOKIE, token, SESSION_LASTS, "")
}

/// Tells the device to drop the token.
fn forget(app: &App) -> HeaderValue {
    cookie(app, COOKIE, "", 0, "")
}

/// Tells the device to keep its mark. At the public address it shows the mark
/// to the names under that address too, so that a second server there knows
/// the device by the same one.
fn keep_mark(app: &App, headers: &HeaderMap, mark: &str) -> HeaderValue {
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok());
    let name = host.map(name_of).unwrap_or_default();
    let domain = match &app.address {
        Some(address) if address.name == name => format!("; Domain={name}"),
        _ => String::new(),
    };
    cookie(app, MARK_COOKIE, mark, MARK_LASTS, &domain)
}

/// A cookie that is kept for `seconds`. The device shows it over HTTPS only
/// when the readers come over it, and keeps it from the scripts of a page.
/// Without a `domain` it goes to this server alone.
fn cookie(app: &App, name: &str, held: &str, seconds: i64, domain: &str) -> HeaderValue {
    let secure = app.address.as_ref().is_some_and(|a| a.secure);
    let https_only = if secure { "; Secure" } else { "" };
    let cookie = format!(
        "{name}={held}; Max-Age={seconds}{domain}; Path=/; HttpOnly; SameSite=Lax{https_only}"
    );
    HeaderValue::from_str(&cookie).expect("a token is letters and digits")
}

/// The answer to a device that is now signed out: 204 No Content, and the
/// token goes.
fn signed_out(app: &App) -> Response {
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, forget(app))]).into_response()
}

/// The device of the request at its sign-in, with a new token and with the
/// mark that it has or a new one, and the answer that tells it to keep both.
fn arrival(app: &App, headers: &HeaderMap) -> (Arrival, Response) {
    let token = sign_in::new_token();
    let mark = mark_of(headers).unwrap_or_else(sign_in::new_token);
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let arrival = Arrival {
        token_hash: sign_in::token_hash(&token),
        mark_hash: sign_in::token_hash(&mark),
        kind: sign_in::device(user_agent.unwrap_or("")),
    };
    let cookies = AppendHeaders([
        (header::SET_COOKIE, keep(app, &token)),
        (header::SET_COOKIE, keep_mark(app, headers, &mark)),
    ]);
    (arrival, (StatusCode::NO_CONTENT, cookies).into_response())
}

/// A password as the reader typed it.
fn checked_password(typed: String) -> Result<String, Error> {
    if typed.chars().count() < PASSWORD_CHARS {
        Err(bad(format!(
            "a password has at least {PASSWORD_CHARS} characters"
        )))
    } else if typed.len() > PASSWORD_BYTES {
        Err(bad("the password is too long"))
    } else {
        Ok(typed)
    }
}

fn too_many_tries() -> Error {
    Error(
        StatusCode::TOO_MANY_REQUESTS,
        "too many tries, wait a quarter of an hour".into(),
    )
}

#[derive(Deserialize)]
pub struct SignIn {
    name: String,
    password: String,
}

pub async fn sign_in_with_password(
    State(app): Shared,
    headers: HeaderMap,
    Json(typed): Json<SignIn>,
) -> Result<Response, Error> {
    let wrong = || bad("wrong name or password");
    // Nobody has a name or a password as long as these, and nothing is kept of them.
    if typed.name.chars().count() > NAME_CHARS || typed.password.len() > PASSWORD_BYTES {
        return Err(wrong());
    }
    let key = name_key(&typed.name);
    let now = now();
    if !app.sign_in_tries.take(key.clone(), now) {
        return Err(too_many_tries());
    }
    let name = typed.name;
    let known = app
        .store
        .run(move |store| store.reader_and_password(&name))
        .await?;
    // A name that nobody has is checked against a hash all the same, so the
    // time of the answer does not tell which names exist.
    let (reader, stored) = known.unzip();
    let right = sign_in::password_is(typed.password, stored).await;
    let reader = match reader {
        Some(reader) if right => reader,
        _ => return Err(wrong()),
    };
    app.sign_in_tries.reset(&key);

    let (arrival, answer) = arrival(&app, &headers);
    app.store
        .run(move |store| store.sign_in(reader, &arrival, now))
        .await?;
    Ok(answer)
}

pub async fn sign_out(State(app): Shared, me: Session) -> Result<Response, Error> {
    app.store
        .run(move |store| store.sign_out(me.reader, me.device))
        .await?;
    Ok(signed_out(&app))
}

pub async fn sign_out_everywhere(State(app): Shared, me: Session) -> Result<Response, Error> {
    app.store
        .run(move |store| store.sign_out_everywhere(me.reader))
        .await?;
    Ok(signed_out(&app))
}

pub async fn sign_out_device(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    app.store
        .run(move |store| store.sign_out(me.reader, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct DeviceName {
    name: String,
}

/// Names a device. An empty name takes the name away.
pub async fn name_device(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
    Json(typed): Json<DeviceName>,
) -> Done {
    let name = match typed.name.trim() {
        "" => None,
        given => Some(checked_name(given)?),
    };
    app.store
        .run(move |store| store.name_device(me.reader, id, name.as_deref()))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn account(State(app): Shared, me: Session) -> Reply<Account> {
    let now = now();
    let account = app.store.run(move |store| store.account(me, now)).await?;
    Ok(Json(account))
}

#[derive(Deserialize)]
pub struct NewPassword {
    old: String,
    new: String,
}

pub async fn change_password(
    State(app): Shared,
    me: Session,
    Json(typed): Json<NewPassword>,
) -> Done {
    let new = checked_password(typed.new)?;
    let stored = app
        .store
        .run(move |store| store.password(me.reader))
        .await?;
    if !app.password_tries.take(me.reader, now()) {
        return Err(too_many_tries());
    }
    if !sign_in::password_is(typed.old, Some(stored)).await {
        return Err(bad("the current password is wrong"));
    }
    app.password_tries.reset(&me.reader);
    let new_hash = sign_in::password_hash(new).await;
    app.store
        .run(move |store| store.set_password(me, &new_hash))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// Invitations

/// The token of an invitation. The page makes the link from it.
#[derive(Serialize)]
pub struct Invitation {
    token: String,
}

fn only_owner(me: Session) -> Result<(), Error> {
    if me.is_owner {
        Ok(())
    } else {
        Err(Error(
            StatusCode::FORBIDDEN,
            "only the owner does this".into(),
        ))
    }
}

pub async fn invite(State(app): Shared, me: Session) -> Reply<Invitation> {
    only_owner(me)?;
    let token = sign_in::new_token();
    let token_hash = sign_in::token_hash(&token);
    let expires_at = now() + INVITATION_LASTS;
    app.store
        .run(move |store| store.invite(&token_hash, expires_at))
        .await?;
    Ok(Json(Invitation { token }))
}

pub async fn invite_again(
    State(app): Shared,
    me: Session,
    Path(id): Path<i64>,
) -> Reply<Invitation> {
    only_owner(me)?;
    let token = sign_in::new_token();
    let token_hash = sign_in::token_hash(&token);
    let expires_at = now() + INVITATION_LASTS;
    app.store
        .run(move |store| store.invite_again(id, &token_hash, expires_at))
        .await?;
    Ok(Json(Invitation { token }))
}

pub async fn remove_reader(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    only_owner(me)?;
    app.store.run(move |store| store.remove_reader(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The error of an invitation that is not there, was taken up or is too old.
fn invitation_error(e: store::Error) -> Error {
    match e {
        store::Error::NotFound => Error(
            StatusCode::NOT_FOUND,
            "this invitation is no longer valid".into(),
        ),
        e => e.into(),
    }
}

pub async fn invited(State(app): Shared, Path(invitation): Path<String>) -> Reply<Invited> {
    let invitation_hash = sign_in::token_hash(&invitation);
    let now = now();
    let invited = app
        .store
        .run(move |store| store.invited(&invitation_hash, now))
        .await
        .map_err(invitation_error)?;
    Ok(Json(invited))
}

#[derive(Deserialize)]
pub struct Accept {
    /// For a reader who has no name yet.
    name: Option<String>,
    password: String,
}

pub async fn accept(
    State(app): Shared,
    Path(invitation): Path<String>,
    headers: HeaderMap,
    Json(typed): Json<Accept>,
) -> Result<Response, Error> {
    let name = match &typed.name {
        Some(given) => Some(checked_name(given)?),
        None => None,
    };
    let password = checked_password(typed.password)?;
    let invitation_hash = sign_in::token_hash(&invitation);
    let now = now();

    // Asked first, so that a link to an invitation that is gone or has expired
    // costs no password hash.
    {
        let invitation_hash = invitation_hash.clone();
        app.store
            .run(move |store| store.invited(&invitation_hash, now))
            .await
            .map_err(invitation_error)?;
    }

    let password_hash = sign_in::password_hash(password).await;
    let (arrival, answer) = arrival(&app, &headers);
    app.store
        .run(move |store| {
            store.accept(
                &invitation_hash,
                name.as_deref(),
                &password_hash,
                &arrival,
                now,
            )
        })
        .await
        .map_err(invitation_error)?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use reqwest::Method;
    use serde_json::{Value, json};

    use super::*;
    use crate::address::Address;
    use crate::testing::{
        OWNER, arrived, call, call_as, no_pictures, refused, server, server_with, site_with_feed,
    };

    /// Invites a reader as the owner and gives the token of the invitation.
    async fn invitation_token(api: &str) -> String {
        let invited = call(Method::POST, format!("{api}/api/readers"), Value::Null).await;
        assert_eq!(invited.status, 200);
        invited.json["token"].as_str().unwrap().to_string()
    }

    /// Takes up an invitation as Ada and gives the token of her session.
    async fn ada(api: &str) -> String {
        let invitation = format!("{api}/api/invitations/{}", invitation_token(api).await);
        let hers = json!({ "name": "Ada", "password": "a long password" });
        let came = call_as("", Method::POST, invitation, hers).await;
        assert_eq!(came.status, 204);
        came.token.unwrap()
    }

    #[tokio::test]
    async fn only_a_device_that_is_signed_in_is_answered() {
        let (api, store) = server_with(no_pictures(), None).await;
        let panel = |token: &'static str| {
            call_as(token, Method::GET, format!("{api}/api/panel"), Value::Null)
        };
        assert_eq!(panel(OWNER).await.status, 200);
        let stranger = panel("stranger").await;
        assert_eq!(
            (stranger.status, stranger.json),
            (401, json!({ "error": "not signed in" }))
        );
        let none = reqwest::get(format!("{api}/api/panel")).await.unwrap();
        assert_eq!(none.status(), 401);

        // A session that was used a while ago lasts its full time again,
        // and one that was not used for long is over.
        const DAY: i64 = 24 * 60 * 60;
        let (used, left) = (now() - 2 * DAY, now() - store::SESSION_LASTS);
        store
            .run(move |store| {
                store.sign_in(1, &arrived("used"), used)?;
                store.sign_in(1, &arrived("left"), left)
            })
            .await
            .unwrap();
        assert_eq!(panel(OWNER).await.token, None);
        assert_eq!(panel("used").await.token.as_deref(), Some("used"));
        assert_eq!(panel("used").await.token, None);
        assert_eq!(panel("left").await.status, 401);
    }

    #[tokio::test]
    async fn a_reader_comes_by_an_invitation_that_works_once() {
        let api = server().await;
        let invitation = format!("{api}/api/invitations/{}", invitation_token(&api).await);
        let accept = |body: Value| call_as("", Method::POST, invitation.clone(), body);
        let asked = call_as("", Method::GET, invitation.clone(), Value::Null).await;
        assert_eq!((asked.status, asked.json), (200, json!({ "name": null })));

        let short = accept(json!({ "name": "Ada", "password": "short" })).await;
        let error = json!({ "error": "a password has at least 8 characters" });
        assert_eq!((short.status, short.json), (400, error));
        let nameless = accept(json!({ "password": "a long password" })).await;
        assert_eq!(nameless.json, json!({ "error": "a name is needed" }));
        let taken = accept(json!({ "name": "owner", "password": "a long password" })).await;
        assert_eq!(taken.json, json!({ "error": "this name is taken" }));

        let came = accept(json!({ "name": " Ada ", "password": "a long password" })).await;
        assert_eq!(came.status, 204);
        let hers = came.token.unwrap();
        let again = accept(json!({ "name": "Ada", "password": "a long password" })).await;
        let error = json!({ "error": "this invitation is no longer valid" });
        assert_eq!((again.status, again.json), (404, error));

        let her_account = call_as(
            &hers,
            Method::GET,
            format!("{api}/api/account"),
            Value::Null,
        )
        .await;
        assert_eq!(her_account.json["name"], "Ada");
        assert_eq!(her_account.json["is_owner"], false);
        assert_eq!(her_account.json["readers"], json!([]));
        assert_eq!(her_account.json["devices"][0]["current"], true);
        let owners = call(Method::GET, format!("{api}/api/account"), Value::Null).await;
        let names: Vec<&Value> = owners.json["readers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|reader| &reader["name"])
            .collect();
        assert_eq!(names, ["Owner", "Ada"]);
    }

    #[tokio::test]
    async fn a_reader_has_their_own_and_reaches_nothing_of_another() {
        let api = server().await;
        let site = site_with_feed().await;
        let hers = ada(&api).await;
        let new = json!({ "feed_url": format!("{site}/feed") });
        call(Method::POST, format!("{api}/api/sources"), new.clone()).await;
        let as_ada = |method: Method, path: &str, body: Value| {
            call_as(&hers, method, format!("{api}{path}"), body)
        };

        let sources = as_ada(Method::GET, "/api/sources", Value::Null).await.json;
        assert_eq!(sources["sources"], json!([]));
        assert_eq!(sources["folders"][0]["name"], "Default");
        assert_ne!(sources["folders"][0]["id"], 1);
        for (method, path) in [
            (Method::PUT, "/api/entries/1/bookmark"),
            (Method::GET, "/api/entries/1/picture"),
            (Method::DELETE, "/api/sources/1"),
            (Method::DELETE, "/api/folders/1"),
        ] {
            assert_eq!(
                as_ada(method, path, Value::Null).await.status,
                404,
                "{path}"
            );
        }
        for (method, path) in [
            (Method::POST, "/api/readers"),
            (Method::POST, "/api/readers/1/invitation"),
            (Method::DELETE, "/api/readers/1"),
        ] {
            refused(
                as_ada(method, path, Value::Null).await,
                403,
                "only the owner does this",
            );
        }

        // The same feed is a source of her own, with marks of her own.
        assert_eq!(as_ada(Method::POST, "/api/sources", new).await.status, 204);
        let bookmarked = as_ada(Method::PUT, "/api/entries/1/bookmark", Value::Null).await;
        assert_eq!(bookmarked.status, 204);
        let hers = as_ada(Method::GET, "/api/bookmarks", Value::Null)
            .await
            .json;
        assert_eq!(hers[0]["headline"], "One");
        let mine = call(Method::GET, format!("{api}/api/bookmarks"), Value::Null).await;
        assert_eq!(mine.json, json!([]));
    }

    #[tokio::test]
    async fn a_reader_signs_in_with_the_name_and_the_password() {
        let api = server().await;
        let hers = ada(&api).await;
        let sign_in = |name: &'static str, password: &'static str| {
            let typed = json!({ "name": name, "password": password });
            call_as("", Method::POST, format!("{api}/api/sign-in"), typed)
        };
        let panel =
            |token: String| call_as(token, Method::GET, format!("{api}/api/panel"), Value::Null);

        let wrong = sign_in("Ada", "a wrong password").await;
        assert_eq!(
            (wrong.status, wrong.json),
            (400, json!({ "error": "wrong name or password" }))
        );
        let nobody = sign_in("Nobody", "a long password").await;
        assert_eq!(
            (nobody.status, nobody.json),
            (400, json!({ "error": "wrong name or password" }))
        );
        let right = sign_in(" ada ", "a long password").await;
        assert_eq!(right.status, 204);

        // Names in other letters are one name in either case, too.
        let invitation = format!("{api}/api/invitations/{}", invitation_token(&api).await);
        let typed = json!({ "name": "Юля", "password": "a long password" });
        assert_eq!(
            call_as("", Method::POST, invitation, typed).await.status,
            204
        );
        assert_eq!(sign_in("юля", "a long password").await.status, 204);
        let phone = right.token.unwrap();
        assert_ne!(phone, hers);
        assert_eq!(panel(phone.clone()).await.status, 200);

        let out = call_as(
            &phone,
            Method::POST,
            format!("{api}/api/sign-out"),
            Value::Null,
        )
        .await;
        assert_eq!((out.status, out.token.as_deref()), (204, Some("")));
        assert_eq!(panel(phone).await.status, 401);
        assert_eq!(panel(hers).await.status, 200);
    }

    #[tokio::test]
    async fn a_name_waits_after_five_wrong_passwords() {
        let api = server().await;
        let hers = ada(&api).await;
        let sign_in = |name: String, password: &'static str| {
            let typed = json!({ "name": name, "password": password });
            call_as("", Method::POST, format!("{api}/api/sign-in"), typed)
        };
        // A name that nobody can have is refused, and not counted.
        for _ in 0..6 {
            assert_eq!(
                sign_in("x".repeat(101), "a long password").await.status,
                400
            );
        }
        for name in ["Ada", "ADA", " ada ", "Ada", "ada"] {
            assert_eq!(sign_in(name.into(), "a wrong password").await.status, 400);
        }
        let late = sign_in("Ada".into(), "a long password").await;
        let error = json!({ "error": "too many tries, wait a quarter of an hour" });
        assert_eq!((late.status, late.json), (429, error));

        // On a device that is signed in she changes the password all the same.
        let typed = json!({ "old": "a long password", "new": "another password" });
        let password = format!("{api}/api/account/password");
        assert_eq!(
            call_as(&hers, Method::PUT, password, typed).await.status,
            204
        );
    }

    #[tokio::test]
    async fn a_change_of_the_password_waits_after_five_wrong_old_ones() {
        let api = server().await;
        let hers = ada(&api).await;
        let change = |old: &'static str| {
            let typed = json!({ "old": old, "new": "another password" });
            let password = format!("{api}/api/account/password");
            call_as(&hers, Method::PUT, password, typed)
        };
        for _ in 0..5 {
            assert_eq!(change("a wrong password").await.status, 400);
        }
        assert_eq!(change("a long password").await.status, 429);
    }

    #[tokio::test]
    async fn a_new_password_signs_the_other_devices_out() {
        let api = server().await;
        let mac = ada(&api).await;
        let typed = json!({ "name": "Ada", "password": "a long password" });
        let phone = call_as(
            "",
            Method::POST,
            format!("{api}/api/sign-in"),
            typed.clone(),
        );
        let phone = phone.await.token.unwrap();
        let change = |old: &'static str, new: &'static str| {
            let typed = json!({ "old": old, "new": new });
            call_as(
                &mac,
                Method::PUT,
                format!("{api}/api/account/password"),
                typed,
            )
        };
        let account_of = |token: String| {
            call_as(
                token,
                Method::GET,
                format!("{api}/api/account"),
                Value::Null,
            )
        };

        let wrong = change("a wrong password", "another password").await;
        assert_eq!(
            wrong.json,
            json!({ "error": "the current password is wrong" })
        );
        assert_eq!(change("a long password", "short").await.status, 400);
        let on_phone = account_of(phone.clone()).await;
        assert_eq!(on_phone.json["devices"].as_array().unwrap().len(), 2);
        assert_eq!(
            change("a long password", "another password").await.status,
            204
        );
        assert_eq!(account_of(phone).await.status, 401);
        let on_mac = account_of(mac.clone()).await;
        assert_eq!(on_mac.json["devices"].as_array().unwrap().len(), 1);

        let old = call_as("", Method::POST, format!("{api}/api/sign-in"), typed).await;
        assert_eq!(old.status, 400);
        let typed = json!({ "name": "Ada", "password": "another password" });
        let new = call_as("", Method::POST, format!("{api}/api/sign-in"), typed).await;
        assert_eq!(new.status, 204);

        // One device is signed out from another, and all of them at once.
        let tablet = new.token.unwrap();
        let listed = account_of(mac.clone()).await.json;
        let other = listed["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|device| device["current"] == false)
            .unwrap();
        let device = format!("{api}/api/devices/{}", other["id"]);
        let signed_out = call_as(&mac, Method::DELETE, device, Value::Null).await;
        assert_eq!(signed_out.status, 204);
        assert_eq!(account_of(tablet).await.status, 401);
        let everywhere = format!("{api}/api/devices");
        let signed_out = call_as(&mac, Method::DELETE, everywhere, Value::Null).await;
        assert_eq!(signed_out.status, 204);
        assert_eq!(account_of(mac).await.status, 401);
    }

    #[tokio::test]
    async fn a_device_has_one_row_and_a_name() {
        let address = Address::parse("https://reader.example").unwrap();
        let (api, _) = server_with(no_pictures(), Some(address)).await;
        let hers = ada(&api).await;
        let http = reqwest::Client::new();
        // Signs Ada in with the cookies, and gives the cookies of the answer.
        let sign_in = |host: &'static str, cookies: String| {
            let typed = json!({ "name": "Ada", "password": "a long password" });
            let request = http.post(format!("{api}/api/sign-in")).header("host", host);
            let request = request.header("cookie", cookies);
            let request = request.header("content-type", "application/json");
            async move {
                let answer = request.body(typed.to_string()).send().await.unwrap();
                let set = answer.headers().get_all("set-cookie").iter();
                let set: Vec<String> = set.map(|c| c.to_str().unwrap().into()).collect();
                assert_eq!(set.len(), 2, "{set:?}");
                set
            }
        };
        let devices = || async {
            let account = format!("{api}/api/account");
            let account = call_as(&hers, Method::GET, account, Value::Null).await;
            account.json["devices"].as_array().unwrap().clone()
        };

        let first = sign_in("reader.example", String::new()).await;
        let mark = first[1].split(';').next().unwrap().to_string();
        assert!(mark.starts_with("device="), "{mark}");
        assert!(first[1].contains("; Domain=reader.example; "), "{first:?}");
        assert!(!first[0].contains("Domain"), "{first:?}");
        assert_eq!(devices().await.len(), 2);
        // The same device again, at another address of the server.
        let again = sign_in("localhost", format!("theme=dark; {mark}")).await;
        assert!(again[1].starts_with(&format!("{mark};")), "{again:?}");
        assert!(!again[1].contains("Domain"), "{again:?}");
        assert_eq!(devices().await.len(), 2);
        // A mark that the server cannot have made is none.
        let made = sign_in("localhost", "device=mine".into()).await;
        assert!(!made[1].starts_with("device=mine"), "{made:?}");
        assert_eq!(devices().await.len(), 3);

        let id = devices().await[0]["id"].clone();
        let device = format!("{api}/api/devices/{id}");
        let name = |token: &str, name: &str| {
            let name = json!({ "name": name });
            call_as(token.to_string(), Method::PATCH, device.clone(), name)
        };
        assert_eq!(name(&hers, " Work ").await.status, 204);
        assert_eq!(devices().await[0]["name"], "Work");
        assert_eq!(name(&hers, &"x".repeat(101)).await.status, 400);
        assert_eq!(name(OWNER, "Mine").await.status, 404);
        assert_eq!(name(&hers, " ").await.status, 204);
        assert_eq!(devices().await[0]["name"], Value::Null);
    }

    #[tokio::test]
    async fn the_owner_gives_a_new_invitation_and_removes_a_reader() {
        let api = server().await;
        let hers = ada(&api).await;
        let account_of = |token: String| {
            call_as(
                token,
                Method::GET,
                format!("{api}/api/account"),
                Value::Null,
            )
        };
        let readers = account_of(OWNER.to_string()).await.json["readers"].clone();
        let id = readers[1]["id"].as_i64().unwrap();

        // With a new invitation she keeps the name and chooses a new password.
        let again = format!("{api}/api/readers/{id}/invitation");
        let token = call(Method::POST, again, Value::Null).await.json["token"].clone();
        let invitation = format!("{api}/api/invitations/{}", token.as_str().unwrap());
        let asked = call_as("", Method::GET, invitation.clone(), Value::Null).await;
        assert_eq!(asked.json, json!({ "name": "Ada" }));
        let typed = json!({ "password": "another password" });
        let came = call_as("", Method::POST, invitation, typed).await;
        assert_eq!(came.status, 204);
        assert_eq!(account_of(hers).await.status, 401);
        let hers = came.token.unwrap();
        assert_eq!(account_of(hers.clone()).await.json["name"], "Ada");

        refused(
            call(Method::DELETE, format!("{api}/api/readers/1"), Value::Null).await,
            400,
            "the owner stays",
        );
        let reader = format!("{api}/api/readers/{id}");
        let removed = call(Method::DELETE, reader.clone(), Value::Null).await;
        assert_eq!(removed.status, 204);
        assert_eq!(call(Method::DELETE, reader, Value::Null).await.status, 404);
        assert_eq!(account_of(hers).await.status, 401);
    }
}
