//! The sign-in, the account of a reader and, for the owner, the readers.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{Done, Error, Reply, Shared, bad, done, name};
use crate::sign_in::{self, INVITATION_LASTS, PASSWORD_BYTES, PASSWORD_CHARS};
use crate::store::{self, Account, Invited, SESSION_LASTS, Session, name_key};
use crate::text::NAME_CHARS;
use crate::{App, now};

/// The cookie in which a device keeps the token of its session.
const COOKIE: &str = "session";

/// What a device asks before it is signed in.
pub fn open() -> Router<Arc<App>> {
    Router::new()
        .route("/api/sign-in", post(sign_in))
        .route("/api/invitations/{token}", get(invited).post(accept))
}

/// What a reader asks about the account.
pub fn own() -> Router<Arc<App>> {
    Router::new()
        .route("/api/sign-out", post(sign_out))
        .route("/api/account", get(account))
        .route("/api/account/password", put(change_password))
        .route("/api/devices", delete(sign_out_everywhere))
        .route("/api/devices/{id}", delete(sign_out_device))
        .route("/api/readers", post(invite))
        .route("/api/readers/{id}", delete(remove_reader))
        .route("/api/readers/{id}/invitation", post(invite_again))
}

/// Lets a request through when it comes with the token of a session, and
/// tells the handler whose session it is.
pub async fn signed_in(State(app): Shared, mut request: Request, next: Next) -> Response {
    let Some(token) = token(request.headers()) else {
        return not_signed_in();
    };
    let (hash, now) = (sign_in::token_hash(&token), now());
    match app.store.run(move |store| store.session(&hash, now)).await {
        Ok(Some(session)) => {
            request.extensions_mut().insert(session);
            let mut response = next.run(request).await;
            let answered = response.headers().contains_key(header::SET_COOKIE);
            if session.renewed && !answered {
                response
                    .headers_mut()
                    .insert(header::SET_COOKIE, keep(&app, &token));
            }
            response
        }
        Ok(None) => not_signed_in(),
        Err(e) => Error::from(e).into_response(),
    }
}

/// The session that `signed_in` found for the request.
impl<S: Sync> FromRequestParts<S> for Session {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Session, Response> {
        let session = parts.extensions.get::<Session>().copied();
        session.ok_or_else(not_signed_in)
    }
}

fn not_signed_in() -> Response {
    Error(StatusCode::UNAUTHORIZED, "not signed in".into()).into_response()
}

fn token(headers: &HeaderMap) -> Option<String> {
    let cookies = headers.get_all(header::COOKIE).into_iter();
    cookies
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .find_map(|cookie| cookie.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        .map(str::to_string)
}

/// Tells the device to keep the token for as long as a session lasts, to
/// show it to this server only, over HTTPS when the readers come over it,
/// and to keep it from the scripts of a page.
fn keep(app: &App, token: &str) -> HeaderValue {
    cookie(app, token, SESSION_LASTS)
}

fn forget(app: &App) -> HeaderValue {
    cookie(app, "", 0)
}

fn cookie(app: &App, token: &str, seconds: i64) -> HeaderValue {
    let secure = app.address.as_ref().is_some_and(|a| a.secure);
    let only = if secure { "; Secure" } else { "" };
    let cookie =
        format!("{COOKIE}={token}; Max-Age={seconds}; Path=/; HttpOnly; SameSite=Lax{only}");
    HeaderValue::from_str(&cookie).expect("a token is letters and digits")
}

/// The answer to a device that is now signed in, or signed out.
fn with(cookie: HeaderValue) -> Response {
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

/// A token for the device of the request, its hash, and the name of the device.
fn new_session(headers: &HeaderMap) -> (String, String, String) {
    let token = sign_in::new_token();
    let said = headers.get(header::USER_AGENT);
    let device = sign_in::device(said.and_then(|value| value.to_str().ok()).unwrap_or(""));
    let hash = sign_in::token_hash(&token);
    (token, hash, device)
}

/// A password as the reader typed it.
fn password(typed: String) -> Result<String, Error> {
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
struct SignIn {
    name: String,
    password: String,
}

async fn sign_in(
    State(app): Shared,
    headers: HeaderMap,
    Json(typed): Json<SignIn>,
) -> Result<Response, Error> {
    let wrong = || bad("wrong name or password");
    // Nobody has a name or a password as long as these, and nothing is kept of them.
    if typed.name.chars().count() > NAME_CHARS || typed.password.len() > PASSWORD_BYTES {
        return Err(wrong());
    }
    let (name, now) = (name_key(&typed.name), now());
    if !app.sign_in_tries.take(name.clone(), now) {
        return Err(too_many_tries());
    }
    let named = name.clone();
    let known = app.store.run(move |store| store.password_of(&named));
    let (reader, hash) = known.await?.unzip();
    let right = sign_in::password_is(typed.password, hash).await;
    let (true, Some(reader)) = (right, reader) else {
        return Err(wrong());
    };
    app.sign_in_tries.right(&name);

    let (token, hash, device) = new_session(&headers);
    app.store
        .run(move |store| store.sign_in(reader, &hash, &device, now))
        .await?;
    Ok(with(keep(&app, &token)))
}

async fn sign_out(State(app): Shared, me: Session) -> Result<Response, Error> {
    app.store
        .run(move |store| store.sign_out(me.reader, me.id))
        .await?;
    Ok(with(forget(&app)))
}

async fn sign_out_everywhere(State(app): Shared, me: Session) -> Result<Response, Error> {
    app.store
        .run(move |store| store.sign_out_everywhere(me.reader))
        .await?;
    Ok(with(forget(&app)))
}

async fn sign_out_device(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    done(
        app.store
            .run(move |store| store.sign_out(me.reader, id))
            .await,
    )
}

async fn account(State(app): Shared, me: Session) -> Reply<Account> {
    let now = now();
    Ok(Json(
        app.store.run(move |store| store.account(me, now)).await?,
    ))
}

#[derive(Deserialize)]
struct NewPassword {
    old: String,
    new: String,
}

async fn change_password(State(app): Shared, me: Session, Json(typed): Json<NewPassword>) -> Done {
    let new = password(typed.new)?;
    let hash = app
        .store
        .run(move |store| store.password(me.reader))
        .await?;
    if !app.password_tries.take(me.reader, now()) {
        return Err(too_many_tries());
    }
    if !sign_in::password_is(typed.old, Some(hash)).await {
        return Err(bad("the current password is wrong"));
    }
    app.password_tries.right(&me.reader);
    let hash = sign_in::password_hash(new).await;
    done(
        app.store
            .run(move |store| store.set_password(me, &hash))
            .await,
    )
}

// Invitations

/// The token of an invitation. The page makes the link from it.
#[derive(Serialize)]
struct Invitation {
    token: String,
}

fn owner(me: Session) -> Result<(), Error> {
    if me.is_owner {
        Ok(())
    } else {
        Err(Error(
            StatusCode::FORBIDDEN,
            "only the owner does this".into(),
        ))
    }
}

async fn invite(State(app): Shared, me: Session) -> Reply<Invitation> {
    owner(me)?;
    let token = sign_in::new_token();
    let (hash, until) = (sign_in::token_hash(&token), now() + INVITATION_LASTS);
    app.store
        .run(move |store| store.invite(&hash, until))
        .await?;
    Ok(Json(Invitation { token }))
}

async fn invite_again(State(app): Shared, me: Session, Path(id): Path<i64>) -> Reply<Invitation> {
    owner(me)?;
    let token = sign_in::new_token();
    let (hash, until) = (sign_in::token_hash(&token), now() + INVITATION_LASTS);
    app.store
        .run(move |store| store.invite_again(id, &hash, until))
        .await?;
    Ok(Json(Invitation { token }))
}

async fn remove_reader(State(app): Shared, me: Session, Path(id): Path<i64>) -> Done {
    owner(me)?;
    done(app.store.run(move |store| store.remove_reader(id)).await)
}

/// An invitation that is not there, was taken up or is too old.
fn void(e: store::Error) -> Error {
    match e {
        store::Error::NotFound => Error(
            StatusCode::NOT_FOUND,
            "this invitation does not hold".into(),
        ),
        e => e.into(),
    }
}

async fn invited(State(app): Shared, Path(invitation): Path<String>) -> Reply<Invited> {
    let (hash, now) = (sign_in::token_hash(&invitation), now());
    let invited = app.store.run(move |store| store.invited(&hash, now));
    Ok(Json(invited.await.map_err(void)?))
}

#[derive(Deserialize)]
struct Accept {
    /// For a reader who has no name yet.
    name: Option<String>,
    password: String,
}

async fn accept(
    State(app): Shared,
    Path(invitation): Path<String>,
    headers: HeaderMap,
    Json(typed): Json<Accept>,
) -> Result<Response, Error> {
    let name = typed.name.as_deref().map(name).transpose()?;
    let password = password(typed.password)?;
    let (invitation, now) = (sign_in::token_hash(&invitation), now());

    // Asked first, so that a link that does not hold costs no password hash.
    let asked = invitation.clone();
    let holds = app.store.run(move |store| store.invited(&asked, now));
    holds.await.map_err(void)?;

    let password = sign_in::password_hash(password).await;
    let (token, hash, device) = new_session(&headers);
    let accepted = app.store.run(move |store| {
        store.accept(&invitation, name.as_deref(), &password, &hash, &device, now)
    });
    accepted.await.map_err(void)?;
    Ok(with(keep(&app, &token)))
}
