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

// the script that sets or takes back the variables
function script(values) {
    const lines = Object.keys(NAMES).map(key => {
        const color = values ? plain(values[key]) : "";
        return color ? "s.setProperty('" + NAMES[key] + "','" + color + "');" : "s.removeProperty('" + NAMES[key] + "');";
    });
    return "(function(){const s=document.documentElement.style;" + lines.join("") + "})();";
}
