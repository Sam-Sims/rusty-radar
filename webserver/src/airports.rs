use std::{env, time::Duration};

use anyhow::{Result, anyhow, ensure};
use axum::{Json, extract::State};
use serde::Deserialize;

use crate::{Airport, AppState, PositionOffset, RecieverLocation, Runway};

#[derive(Debug, Deserialize)]
struct RawAPIAirport {
    ident: String,
    latitude_deg: f64,
    longitude_deg: f64,
    runways: Vec<RawAPIRunway>,
}

#[derive(Debug, Deserialize)]
struct RawAPIRunway {
    le_ident: String,
    le_latitude_deg: Option<String>,
    le_longitude_deg: Option<String>,
    he_ident: String,
    he_latitude_deg: Option<String>,
    he_longitude_deg: Option<String>,
    closed: String,
}

impl TryFrom<(RawAPIRunway, &RecieverLocation)> for Runway {
    type Error = anyhow::Error;

    fn try_from((raw, receiver): (RawAPIRunway, &RecieverLocation)) -> Result<Self> {
        ensure!(raw.closed == "0", "runway closed");

        let le_lat = raw
            .le_latitude_deg
            .ok_or_else(|| anyhow!("missing le lattitude"))?
            .parse::<f64>()?;
        let le_lon = raw
            .le_longitude_deg
            .ok_or_else(|| anyhow!("missing le longitude"))?
            .parse::<f64>()?;

        let he_lat = raw
            .he_latitude_deg
            .ok_or_else(|| anyhow!("missing he lattitude"))?
            .parse::<f64>()?;
        let he_lon = raw
            .he_longitude_deg
            .ok_or_else(|| anyhow!("missing he longitude"))?
            .parse::<f64>()?;

        let start = PositionOffset::new(receiver.lat, receiver.lon, le_lat, le_lon);
        let end = PositionOffset::new(receiver.lat, receiver.lon, he_lat, he_lon);

        Ok(Self {
            start,
            end,
            start_ident: raw.le_ident,
            end_ident: raw.he_ident,
        })
    }
}

impl TryFrom<(RawAPIAirport, &RecieverLocation)> for Airport {
    type Error = anyhow::Error;

    fn try_from((raw, receiver): (RawAPIAirport, &RecieverLocation)) -> Result<Self> {
        let position_offset = PositionOffset::new(
            receiver.lat,
            receiver.lon,
            raw.latitude_deg,
            raw.longitude_deg,
        );
        let runways = raw
            .runways
            .into_iter()
            .filter_map(|runway| Runway::try_from((runway, receiver)).ok())
            .collect();
        Ok(Self {
            icao: raw.ident,
            position_offset,
            runways,
        })
    }
}

pub async fn fetch_airpot(
    client: &reqwest::Client,
    icao: &str,
    token: &str,
    my_location: &RecieverLocation,
) -> Result<Airport> {
    let mut url = reqwest::Url::parse(&format!("https://airportdb.io/api/v1/airport/{icao}"))?;

    url.query_pairs_mut().append_pair("apiToken", token);

    let raw = client
        .get(url)
        .send()
        .await
        .map_err(reqwest::Error::without_url)?
        .error_for_status()
        .map_err(reqwest::Error::without_url)?
        .json::<RawAPIAirport>()
        .await
        .map_err(reqwest::Error::without_url)?;

    Airport::try_from((raw, my_location))
}

pub(super) async fn spawn_ingest_loop(state: AppState, receiver_location: RecieverLocation) {
    let client = reqwest::Client::new();

    let token = env::var("AIRPORT_DB_TOKEN").expect("AIRPORT_DB_TOKEN not set");
    let icao = env::var("RUSTY_RADAR_AIRPORT").expect("RUSTY_RADAR_AIRPORT not set");

    loop {
        let result = fetch_airpot(&client, &icao, &token, &receiver_location).await;

        let interval = match result {
            Ok(airport) => {
                *state.airport.write().await = Some(airport);
                Duration::from_secs(86400)
            }
            Err(error) => {
                tracing::error!(%error, %icao, "airport fetch failed");
                Duration::from_secs(300)
            }
        };
        tokio::time::sleep(interval).await;
    }
}

pub(super) async fn get_airport(State(state): State<AppState>) -> Json<Option<Airport>> {
    let airport = state.airport.read().await.clone();
    Json(airport)
}
