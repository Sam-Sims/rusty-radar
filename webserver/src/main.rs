use std::{env, sync::Arc};

use askama::Template;
use axum::{Router, extract::State, http::StatusCode, response::Html, routing::get};
use geo::{Bearing, Distance, Geodesic, Point};
use serde::Serialize;
use tokio::sync::RwLock;

mod aircraft;
mod airports;
mod antenna;

use aircraft::{Aircraft, DataSource};

use crate::airports::get_airport;

// pub static MY_LAT: LazyLock<Result<f64>> = LazyLock::new(|| {
//     env::var("RUSTY_RADAR_LAT")
//         .context("RUSTY_RADAR_LAT env var must be set")?
//         .parse::<f64>()
//         .context("Cannot parse RUSTY_RADAR_LAT to float")
// });

// pub static MY_LON: LazyLock<Result<f64>> = LazyLock::new(|| {
//     env::var("RUSTY_RADAR_LON")
//         .context("RUSTY_RADAR_LON env var must be set")?
//         .parse::<f64>()
//         .context("Cannot parse RUSTY_RADAR_LON to float")
// });

#[derive(Clone)]
struct AppState {
    data_source: DataSource,
    aircraft: Arc<RwLock<Vec<Aircraft>>>,
    airport: Arc<RwLock<Option<Airport>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PositionOffset {
    x: f64,
    y: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecieverLocation {
    lat: f64,
    lon: f64,
}

impl PositionOffset {
    pub fn new(my_lat: f64, my_lon: f64, target_lat: f64, target_lon: f64) -> Self {
        let me = Point::new(my_lon, my_lat);
        let aircraft = Point::new(target_lon, target_lat);

        let distance = Geodesic.distance(me, aircraft);
        let bearing = Geodesic.bearing(me, aircraft).to_radians();

        PositionOffset {
            x: distance * bearing.sin(),
            y: distance * bearing.cos(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Airport {
    icao: String,
    position_offset: PositionOffset,
    runways: Vec<Runway>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Runway {
    start: PositionOffset,
    end: PositionOffset,
    start_ident: String,
    end_ident: String,
}

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate<'a> {
    name: &'a str,
}

async fn index() -> Result<Html<String>, StatusCode> {
    let template = IndexTemplate { name: "SAM" };
    let html = template.render().map_err(|error| {
        tracing::error!("failure {:?}", error);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    Ok(Html(html))
}

async fn status() {}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let port = env::var("RUSTY_RADAR_PORT").unwrap_or_else(|_| "3000".to_string());
    let data_dir = env::var("RUSTY_RADAR_DATA");
    let my_lon = env::var("RUSTY_RADAR_LON").unwrap().parse::<f64>().unwrap();
    let my_lat = env::var("RUSTY_RADAR_LAT").unwrap().parse::<f64>().unwrap();
    let my_location = RecieverLocation {
        lat: my_lat,
        lon: my_lon,
    };

    let aircraft = Arc::new(RwLock::new(Vec::new()));
    let airport = Arc::new(RwLock::new(None));

    let state = AppState {
        data_source: DataSource::Web,
        aircraft: aircraft,
        airport: airport,
    };

    tokio::spawn(aircraft::spawn_ingest_loop(
        state.clone(),
        my_location.clone(),
    ));
    tokio::spawn(airports::spawn_ingest_loop(state.clone(), my_location));

    let api = Router::new()
        .route("/aircraft", get(aircraft::get_aircraft))
        .route("/airports", get(get_airport))
        .route("/status", get(status))
        .with_state(state);

    let app = Router::new().route("/", get(index)).nest("/api", api);

    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    tracing::info!("Running server on {addr}");
    axum::serve(listener, app).await.unwrap();
}
