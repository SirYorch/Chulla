use crate::state::SharedState;
use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};

pub mod account;
pub mod events;
pub mod tickets;

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/auth/signup", post(account::signup))
        .route("/api/v1/auth/login", post(account::login))
        .route("/api/v1/auth/refresh", post(account::refresh))
        .route("/api/v1/auth/recover", post(account::recover))
        .route("/api/v1/me", get(account::me).patch(account::update_me))
        .route("/api/v1/events", get(events::list).post(events::create))
        .route("/api/v1/events/mine", get(events::mine))
        .route(
            "/api/v1/events/{id}",
            get(events::get)
                .patch(events::update)
                .delete(events::cancel),
        )
        .route("/api/v1/events/{id}/attendees", get(events::attendees))
        .route("/api/v1/events/{id}/stats", get(events::stats))
        .route("/api/v1/events/{id}/raffle", post(events::raffle))
        .route(
            "/api/v1/events/{id}/banner",
            post(events::upload_banner)
                .layer(DefaultBodyLimit::max(events::MAX_BANNER_BYTES + 1024)),
        )
        .route(
            "/api/v1/events/{id}/announcements",
            get(events::list_announcements).post(events::create_announcement),
        )
        .route("/api/v1/tickets/checkout", post(tickets::checkout))
        .route("/api/v1/tickets/mine", get(tickets::my_tickets))
        .route("/api/v1/tickets/{id}", get(tickets::get_ticket))
        .route("/api/v1/tickets/{id}/qr", post(tickets::sign_qr))
        .route(
            "/api/v1/tickets/{id}/payment-request",
            get(tickets::payment_request_for_ticket),
        )
        .route("/api/v1/payments/confirm", post(tickets::confirm_payments))
        .route("/api/v1/qr/public-key", get(tickets::qr_public_key))
        .route("/api/v1/checkin", post(tickets::checkin))
        .route("/api/v1/checkin/snapshot", get(tickets::checkin_snapshot))
        .route("/api/v1/checkin/offline", post(tickets::offline_checkin))
        .route("/api/v1/scanner/devices", post(tickets::register_scanner))
        .route("/api/v1/webhooks/payments", post(tickets::payment_webhook))
}

async fn health() -> &'static str {
    "ok"
}
