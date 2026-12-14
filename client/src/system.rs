//! Estadísticas del sistema para el panel de depuración (F3).
//!
//! Se refrescan una vez por segundo para no encarecer el frame. La GPU se
//! consulta a través de `sysinfo`; si el sistema o el driver no exponen su uso,
//! `gpu_percent` queda en `None` y el HUD muestra «GPU N/D».

use sysinfo::{Gpus, System};

pub struct SystemStats {
    system: Option<System>,
    gpus: Option<Gpus>,
    pub cpu_percent: f32,
    pub mem_used_gb: f32,
    pub mem_total_gb: f32,
    pub gpu_percent: Option<f32>,
    pub gpu_name: String,
    pub os: String,
    pub arch: String,
}

impl SystemStats {
    pub fn new() -> Self {
        // `new_all` escanea todos los procesos y en Android usa `kcmp`, una
        // syscall bloqueada por seccomp (SIGSYS). Para F3 solo hacen falta CPU
        // y memoria, así que se crea el sistema vacío y se refrescan esas dos
        // secciones.
        let mut system = System::new().ok();
        if let Some(system) = &mut system {
            // El primer refresco de CPU da 0 porque necesita dos muestras;
            // el siguiente ya calcula el uso real.
            system.refresh_cpu_usage();
            system.refresh_memory();
        }
        let gpus = Gpus::new_with_refreshed_list().ok();
        let os = System::long_os_version()
            .ok()
            .filter(|os| !os.trim().is_empty())
            .unwrap_or_else(|| std::env::consts::OS.to_string());
        let arch = System::cpu_arch();
        let mut stats = Self {
            system,
            gpus,
            cpu_percent: 0.0,
            mem_used_gb: 0.0,
            mem_total_gb: 0.0,
            gpu_percent: None,
            gpu_name: String::new(),
            os,
            arch,
        };
        stats.refresh();
        stats
    }

    pub fn refresh(&mut self) {
        if let Some(system) = &mut self.system {
            system.refresh_cpu_usage();
            system.refresh_memory();
            self.cpu_percent = system.global_cpu_usage().clamp(0.0, 100.0);
            let gb = 1024.0 * 1024.0 * 1024.0;
            self.mem_total_gb = system.total_memory() as f32 / gb;
            self.mem_used_gb = system.used_memory() as f32 / gb;
        }
        if let Some(gpus) = &mut self.gpus {
            gpus.refresh(true);
            // Se prefiere la primera GPU que exponga uso; si ninguna lo hace,
            // se conserva el nombre de la primera para el panel.
            self.gpu_name = gpus
                .first()
                .map(|gpu| gpu.model().or(gpu.vendor()).unwrap_or("GPU").to_string())
                .unwrap_or_default();
            self.gpu_percent = gpus.iter().find_map(|gpu| gpu.usage());
        }
    }
}
