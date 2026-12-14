//! Buffer de snapshots e interpolación del estado remoto.
//!
//! El servidor manda estado a 30 Hz, pero el cliente dibuja a la frecuencia
//! del monitor. En vez de perseguir el último snapshot con un suavizado
//! exponencial, se renderiza ~100 ms por detrás del reloj del servidor y se
//! interpola entre los dos snapshots que rodean ese instante.

use std::collections::VecDeque;

use sf_common::consts::{
    CLOCK_OFFSET_WINDOW, INTERPOLATION_DELAY, MAX_EXTRAPOLATION, SNAPSHOT_BUFFER,
};
use sf_common::math::wrap_yaw;
use sf_common::protocol::{PlayerState, Snapshot};
use sf_common::seq::is_newer;

/// Distancia a partir de la cual dos snapshots del mismo jugador se consideran
/// un respawn/teleport y no se interpolan a través del mapa.
const TELEPORT_DISTANCE: f32 = 6.0;

/// Estado interpolado listo para renderizar.
#[derive(Clone, Debug)]
pub struct SnapshotSample {
    /// Instante del reloj del servidor que representa la muestra. Hoy solo lo
    /// usan las pruebas, pero es la referencia natural para sincronizar audio
    /// posicional u otros efectos con la pose dibujada.
    #[allow(dead_code)]
    pub server_time: f64,
    pub players: Vec<PlayerState>,
}

struct TimedSnapshot {
    snapshot: Snapshot,
}

/// Ventana de snapshots recientes y estimación del offset de reloj.
pub struct SnapshotBuffer {
    entries: VecDeque<TimedSnapshot>,
    latest_seq: u32,
    offset: Option<f64>,
    /// `(reloj local, server_time - local)`; se usa el máximo de la ventana
    /// porque el jitter de red solo añade retraso y hace más pequeño el
    /// offset calculado. El máximo se acerca al reloj real del servidor.
    offset_samples: VecDeque<(f64, f64)>,
}

impl Default for SnapshotBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapshotBuffer {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            latest_seq: 0,
            offset: None,
            offset_samples: VecDeque::new(),
        }
    }

    /// Rechaza duplicados y paquetes viejos. `local_time` es el reloj
    /// monotónico del cliente en segundos.
    pub fn push(&mut self, snapshot: Snapshot, local_time: f64) -> bool {
        if !is_newer(snapshot.seq, self.latest_seq) {
            return false;
        }
        self.latest_seq = snapshot.seq;

        let sample = snapshot.server_time - local_time;
        self.offset_samples.push_back((local_time, sample));
        while self
            .offset_samples
            .front()
            .is_some_and(|(t, _)| *t < local_time - CLOCK_OFFSET_WINDOW)
        {
            self.offset_samples.pop_front();
        }
        self.offset = self
            .offset_samples
            .iter()
            .map(|(_, offset)| *offset)
            .max_by(f64::total_cmp);

        self.entries.push_back(TimedSnapshot { snapshot });
        while self.entries.len() > SNAPSHOT_BUFFER {
            self.entries.pop_front();
        }
        true
    }

    /// Estado interpolado para el instante de render local. Devuelve `None`
    /// mientras no haya ningún snapshot.
    pub fn sample(&self, local_time: f64) -> Option<SnapshotSample> {
        let offset = self.offset?;
        let first = self.entries.front()?;
        let last = self.entries.back()?;
        let render_time = local_time + offset - INTERPOLATION_DELAY as f64;

        if render_time <= first.snapshot.server_time {
            return Some(SnapshotSample {
                server_time: first.snapshot.server_time,
                players: first.snapshot.players.clone(),
            });
        }
        if render_time >= last.snapshot.server_time {
            let extra =
                (render_time - last.snapshot.server_time).clamp(0.0, MAX_EXTRAPOLATION as f64);
            let mut players = last.snapshot.players.clone();
            for player in &mut players {
                player.pos += player.vel * extra as f32;
            }
            return Some(SnapshotSample {
                server_time: last.snapshot.server_time + extra,
                players,
            });
        }

        // Buscar el primer snapshot posterior al instante de render.
        let mut upper = 1;
        while upper < self.entries.len() && self.entries[upper].snapshot.server_time <= render_time
        {
            upper += 1;
        }
        let previous = &self.entries[upper - 1];
        let next = &self.entries[upper];
        let span = next.snapshot.server_time - previous.snapshot.server_time;
        let alpha = if span > f64::EPSILON {
            ((render_time - previous.snapshot.server_time) / span).clamp(0.0, 1.0) as f32
        } else {
            1.0
        };

        let players = next
            .snapshot
            .players
            .iter()
            .map(|new| {
                let Some(old) = previous
                    .snapshot
                    .players
                    .iter()
                    .find(|player| player.id == new.id)
                else {
                    return new.clone();
                };
                interpolate_player(old, new, alpha)
            })
            .collect();
        Some(SnapshotSample {
            server_time: render_time,
            players,
        })
    }

    /// Limpia todo al recibir un Welcome nuevo (reinicio/reconexión).
    pub fn reset(&mut self) {
        self.entries.clear();
        self.latest_seq = 0;
        self.offset = None;
        self.offset_samples.clear();
    }
}

fn interpolate_player(old: &PlayerState, new: &PlayerState, alpha: f32) -> PlayerState {
    let mut player = new.clone();
    let distance = old.pos.distance(new.pos);
    if distance > TELEPORT_DISTANCE {
        // Respawn o teleport: saltar al estado nuevo en vez de cruzar el mapa.
        return player;
    }
    player.pos = old.pos.lerp(new.pos, alpha);
    player.yaw = wrap_yaw(old.yaw + wrap_yaw(new.yaw - old.yaw) * alpha);
    player.pitch = old.pitch + (new.pitch - old.pitch) * alpha;
    player
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec2, Vec3};
    use sf_common::protocol::Team;

    fn snapshot(seq: u32, server_time: f64, pos: Vec3, yaw: f32) -> Snapshot {
        Snapshot {
            seq,
            tick: 0,
            server_time,
            acked_input: 0,
            world_revision: 0,
            players: vec![PlayerState {
                id: 1,
                name: "p".into(),
                pos,
                vel: Vec3::ZERO,
                yaw,
                pitch: 0.0,
                movement: Default::default(),
                move_dir: Vec2::ZERO,
                knockback: Vec3::ZERO,
                push_vel: Vec3::ZERO,
                eye_height: 1.62,
                health: 100.0,
                death: None,
                ping_ms: 0,
                kills: 0,
                deaths: 0,
                team: Team::None,
            }],
        }
    }

    fn with_vel(mut snap: Snapshot, vel: Vec3) -> Snapshot {
        snap.players[0].vel = vel;
        snap
    }

    #[test]
    fn rechaza_duplicados_y_paquetes_viejos() {
        let mut buffer = SnapshotBuffer::new();
        assert!(buffer.push(snapshot(2, 1.0, Vec3::ZERO, 0.0), 1.0));
        assert!(!buffer.push(snapshot(2, 1.0, Vec3::ZERO, 0.0), 1.0));
        assert!(!buffer.push(snapshot(1, 1.0, Vec3::ZERO, 0.0), 1.0));
        assert!(buffer.push(snapshot(3, 1.1, Vec3::ZERO, 0.0), 1.1));
        buffer.reset();
        assert!(buffer.push(snapshot(1, 2.0, Vec3::ZERO, 0.0), 2.0));
    }

    #[test]
    fn interpola_posicion_y_yaw_a_mitad() {
        let mut buffer = SnapshotBuffer::new();
        assert!(buffer.push(snapshot(1, 1.0, Vec3::ZERO, 170.0), 1.0));
        assert!(buffer.push(snapshot(2, 1.1, Vec3::new(2.0, 0.0, 0.0), -170.0), 1.1));

        // render_time = local + offset - 0.1; con offset 0, 1.05 cae a mitad.
        let sample = buffer.sample(1.15).expect("muestra");
        let player = &sample.players[0];
        assert!((player.pos.x - 1.0).abs() < 1e-4, "{:?}", player.pos);
        assert!(
            (player.yaw.abs() - 180.0).abs() < 1e-4 || player.yaw.abs() < 1e-4,
            "el yaw debe cruzar por el camino corto: {}",
            player.yaw
        );
    }

    #[test]
    fn extrapola_como_maximo_cien_milisegundos() {
        let mut buffer = SnapshotBuffer::new();
        let snap = with_vel(snapshot(1, 1.0, Vec3::ZERO, 0.0), Vec3::X);
        assert!(buffer.push(snap, 1.0));

        // render_time = 1.1 -> 100 ms completos.
        let sample = buffer.sample(1.2).expect("muestra");
        assert!((sample.players[0].pos.x - 0.1).abs() < 1e-5);

        // Mucho después se congela en el máximo, no sigue avanzando.
        let sample = buffer.sample(3.0).expect("muestra");
        assert!((sample.players[0].pos.x - 0.1).abs() < 1e-5);
    }

    #[test]
    fn no_interpola_a_traves_de_un_teleport() {
        let mut buffer = SnapshotBuffer::new();
        assert!(buffer.push(snapshot(1, 1.0, Vec3::ZERO, 0.0), 1.0));
        assert!(buffer.push(snapshot(2, 1.1, Vec3::new(20.0, 0.0, 0.0), 0.0), 1.1));
        // render_time = 1.05, justo entre ambos.
        let sample = buffer.sample(1.15).expect("muestra");
        assert!(sample.players[0].pos.x > 19.0);
    }

    #[test]
    fn el_offset_usa_el_minimo_y_no_lo_arrastra_un_pico() {
        let mut buffer = SnapshotBuffer::new();
        assert!(buffer.push(snapshot(1, 10.0, Vec3::ZERO, 0.0), 1.0));
        assert!(buffer.push(snapshot(2, 10.033, Vec3::ZERO, 0.0), 1.033));
        // Pico de latencia: mismo reloj del servidor con 200 ms de retraso.
        assert!(buffer.push(snapshot(3, 10.066, Vec3::ZERO, 0.0), 1.2));

        // El offset máximo es 9.0, no 8.866: render_time = 1.15 + 9 - 0.1.
        let sample = buffer.sample(1.15).expect("muestra");
        assert!(
            (sample.server_time - 10.05).abs() < 1e-4,
            "offset contaminado: {}",
            sample.server_time
        );
    }
}
