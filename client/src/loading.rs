//! Etapas de la pantalla de carga.
//!
//! El arranque y la unión a una partida comparten pantalla pero no las mismas
//! etapas: el arranque construye mapa, texturas y scripts por su cuenta,
//! mientras que la unión espera a lo que manda el servidor (conexión y
//! `WorldState`). Cada etapa muestra un texto concreto arriba a la izquierda
//! y mueve la barra de progreso que hay a todo ancho al pie.

/// Segundos mínimos que se muestra cada etapa. El trabajo de un mapa pequeño
/// puede terminar en milisegundos; sin este mínimo las etiquetas
/// parpadearían y no se llegarían a leer.
pub const LOAD_STAGE_MIN: f32 = 0.4;

/// Techo de la etapa de mapa al unirse. Si el servidor no manda el mundo (o
/// los fragmentos se pierden), la carga no debe quedarse colgada eternamente.
pub const LOAD_JOIN_MAP_TIMEOUT: f32 = 4.0;

/// De dónde viene la pantalla de carga.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoadOrigin {
    /// Arranque del proceso: el cliente carga sus propios recursos.
    Startup,
    /// Unión a partida: gran parte de la carga depende del servidor.
    Join,
}

/// Etapa visible en la pantalla de carga.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoadStage {
    /// Espera al `Welcome` del servidor.
    Connecting,
    /// Mapa: malla local al arrancar, `WorldState` al unirse.
    Map,
    /// Texturas: piel del jugador y recursos de GPU.
    Textures,
    /// Scripts: intérprete del `mod.lua` del mod activo.
    Scripts,
}

impl LoadStage {
    /// Texto pequeño que se muestra arriba a la izquierda.
    pub fn label(self) -> &'static str {
        match self {
            LoadStage::Connecting => "Conectando…",
            LoadStage::Map => "Cargando mapa…",
            LoadStage::Textures => "Cargando texturas…",
            LoadStage::Scripts => "Cargando scripts Lua…",
        }
    }
}

/// Etapas de cada origen, en el orden en que se muestran.
pub fn stages(origin: LoadOrigin) -> &'static [LoadStage] {
    match origin {
        LoadOrigin::Startup => &[LoadStage::Map, LoadStage::Textures, LoadStage::Scripts],
        LoadOrigin::Join => &[LoadStage::Connecting, LoadStage::Map],
    }
}

/// Progreso global en `0..=1`: avanza dentro de la etapa actual y salta al
/// completarla. En la unión la duración la marca el servidor, así que la
/// fracción se frena por debajo de 1 para no enseñar una barra al 100 % mientras
/// todavía se espera.
pub fn loading_progress(origin: LoadOrigin, stage: LoadStage, stage_timer: f32) -> f32 {
    let list = stages(origin);
    let index = list
        .iter()
        .position(|candidate| *candidate == stage)
        .unwrap_or(0) as f32;
    let total = list.len() as f32;
    let mut fraction = (stage_timer / LOAD_STAGE_MIN).clamp(0.0, 1.0);
    if origin == LoadOrigin::Join {
        fraction = fraction.min(0.85);
    }
    ((index + fraction) / total).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_etapa_tiene_su_texto() {
        let startup: Vec<_> = stages(LoadOrigin::Startup)
            .iter()
            .map(|stage| stage.label())
            .collect();
        assert_eq!(
            startup,
            vec![
                "Cargando mapa…",
                "Cargando texturas…",
                "Cargando scripts Lua…"
            ]
        );
        assert!(
            startup
                .iter()
                .all(|label| !label.is_empty() && *label != "Cargando...")
        );

        let join: Vec<_> = stages(LoadOrigin::Join)
            .iter()
            .map(|stage| stage.label())
            .collect();
        assert_eq!(join, vec!["Conectando…", "Cargando mapa…"]);

        // Ninguna etiqueta repetida dentro del mismo origen.
        for labels in [startup, join] {
            let mut unique = labels.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), labels.len(), "etiqueta repetida: {labels:?}");
        }
    }

    #[test]
    fn el_progreso_avanza_sin_retroceder() {
        let mut last = 0.0;
        for step in 0..40 {
            let progress = loading_progress(LoadOrigin::Startup, LoadStage::Map, step as f32 * 0.1);
            assert!(
                progress >= last,
                "el progreso no puede retroceder: {progress} < {last}"
            );
            last = progress;
        }
        // La etapa del mapa no puede pasar de su tercio del total.
        assert!(last <= 1.0 / 3.0 + 1e-4);

        let textures = loading_progress(LoadOrigin::Startup, LoadStage::Textures, LOAD_STAGE_MIN);
        assert!((textures - 2.0 / 3.0).abs() < 1e-4);

        let scripts = loading_progress(LoadOrigin::Startup, LoadStage::Scripts, LOAD_STAGE_MIN);
        assert!((scripts - 1.0).abs() < 1e-4);
    }

    #[test]
    fn la_union_no_marca_el_cien_por_cien_mientras_espera() {
        let waiting = loading_progress(LoadOrigin::Join, LoadStage::Map, 60.0);
        assert!(
            waiting < 1.0,
            "esperar al servidor no puede llenar la barra"
        );
        assert!(waiting > 0.5);

        // Tras completar la etapa de conexión, el mapa empieza por la mitad.
        let start = loading_progress(LoadOrigin::Join, LoadStage::Map, 0.0);
        assert!((start - 0.5).abs() < 1e-4);
    }
}
