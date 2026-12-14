-- Manifiesto y comportamiento del mod Boykisser.
--
-- `mod.lua` es el manifiesto del mod y añade comportamiento. La piel sigue
-- siendo del jugador; los hooks reciben un estado de solo lectura y devuelven
-- una pose cosmética. El servidor no ejecuta este mod (`server = false`):
-- todo lo que hace es visual.
mod = {
    id = "boykisser",
    name = "Boykisser",
    description = "Piel de gato (boykisser) con respiración y parpadeo controlados por Lua.",
    version = "1.2.0",
    author = "foxorange224",
    license = "MIT",
    kind = "both",
    model = "boykisser.mimodel",
    -- Texturas por clave lógica. `body` es obligatoria; el resto son
    -- opcionales y, si faltan, el renderer usa `body` y deja un aviso.
    textures = {
        body = "texture128.png",
        eyes = "ojos.png",
        eyes_closed = "ojos_cerrado.png",
        mouth = "boca.png",
        nose = "nariz.png",
        eyebrows = "cejas.png",
    },
    permissions = { "skin.animate", "skin.blink", "camera", "player.read", "world.read" },
    client = true,
    server = false,
}

-- Respiración suave y un ligero balanceo de la cabeza. Las rotaciones van en
-- grados y se suman a las del rig normal.
function mod.on_animate(state)
    local t = state.time
    local breathe = math.sin(t * 1.7) * 0.55
    local idle = 1.0 - math.min(state.walk, 1.0)
    return {
        bones = {
            body = { x = breathe * 0.25, y = 0.0, z = 0.0 },
            head = { x = math.sin(t * 1.3) * 0.7 * idle, y = 0.0, z = 0.0 },
            left_arm = { x = math.sin(t * 1.1) * 0.8 * idle, y = 0.0, z = 0.0 },
            right_arm = { x = math.sin(t * 1.1 + 0.4) * 0.8 * idle, y = 0.0, z = 0.0 },
        },
    }
end

-- Parpadeo periódico: 0 = ojos abiertos, 1 = cerrados. El renderer alterna
-- entre las texturas `ojos.png` y `ojos_cerrado.png`; no deforma la geometría.
function mod.on_blink(state)
    local period = 4.2
    local t = state.time % period
    local duration = 0.16
    if t < duration then
        return math.sin(t / duration * math.pi)
    end
    return 0.0
end
