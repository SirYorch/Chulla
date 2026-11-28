use crate::state::SharedState;
use axum::{
    Router,
    routing::{get, post},
};

pub mod events;
pub mod tickets;

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/events", get(events::list).post(events::create))
        .route(
            "/api/v1/events/{id}",
            get(events::get)
                .patch(events::update)
                .delete(events::cancel),
        )
        .route("/api/v1/tickets/checkout", post(tickets::checkout))
        .route("/api/v1/tickets/mine", get(tickets::my_tickets))
        .route("/api/v1/tickets/{id}", get(tickets::get_ticket))
        .route("/api/v1/tickets/{id}/qr", post(tickets::sign_qr))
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
