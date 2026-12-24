.pragma library
// The page takes the accent of the desktop: the person's, or the one of the
// look. Its styles use five variables and fall back on Raye's violet
// (deploy/brand-cinny.py), so nothing is set for the default accent.

const NAMES = { accent: "--raye-accent", light: "--raye-accent-light", text: "--raye-accent-text", soft: "--raye-accent-soft", on: "--raye-accent-on" };

// only a plain colour goes into the page
function plain(color) {
    const match = /^#(?:[0-9a-f]{2})?([0-9a-f]{6})$/i.exec(String(color));
    return match ? "#" + match[1].toLowerCase() : "";
}

function luminance(color) {
    const part = at => {
        const v = parseInt(color.slice(at, at + 2), 16) / 255;
        return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * part(1) + 0.7152 * part(3) + 0.0722 * part(5);
}

// The page is dark at any hour, the desktop is not: by day its accent for
// text is a dark one. So links and badges have the accent itself, lighter in
// the same hue until it reads on the lightest surface of the page.
const SURFACE = "#222128";
const READABLE = 5;
function readable(color) {
    return (luminance(color) + 0.05) / (luminance(SURFACE) + 0.05) >= READABLE;
}
function onDark(color) {
    if (!color || readable(color))
        return color;
    const [r, g, b] = [1, 3, 5].map(at => parseInt(color.slice(at, at + 2), 16) / 255);
    const high = Math.max(r, g, b), low = Math.min(r, g, b), spread = high - low;
    const start = (high + low) / 2;
    const saturation = spread ? spread / (1 - Math.abs(2 * start - 1)) : 0;
    const hue = !spread ? 0 : high === r ? (g - b) / spread + 6 : high === g ? (b - r) / spread + 2 : (r - g) / spread + 4;
    for (let lightness = start; lightness < 1; lightness += 0.02) {
        const wide = saturation * Math.min(lightness, 1 - lightness);
        const shown = "#" + [0, 8, 4].map(n => {
            const k = (n + hue * 2) % 12;
            return Math.round(255 * (lightness - wide * Math.max(-1, Math.min(k - 3, 9 - k, 1)))).toString(16).padStart(2, "0");
        }).join("");
        if (readable(shown))
            return shown;
    }
    return "#ffffff";
}

// the script that sets or takes back the variables
function script(values) {
    const lines = Object.keys(NAMES).map(key => {
        const given = values ? plain(values[key === "text" ? "accent" : key]) : "";
        const color = key === "text" || key === "light" ? onDark(given) : given;
        return color ? "s.setProperty('" + NAMES[key] + "','" + color + "');" : "s.removeProperty('" + NAMES[key] + "');";
    });
    return "(function(){const s=document.documentElement.style;" + lines.join("") + "})();";
}
