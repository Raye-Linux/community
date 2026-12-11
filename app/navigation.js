// Where a link may open from the Raye Community window: the chat and the
// Raye account sign-in stay in the window, every other web page goes to
// the browser, and anything that is not a web page is refused.
.pragma library

function origin(url) {
    var m = /^([a-z][a-z0-9+.-]*):\/\/([^\/?#@]*@)?([^\/?#]*)/i.exec(String(url));
    if (!m)
        return "";
    var scheme = m[1].toLowerCase();
    if (m[2])
        return ""; // user:password@host: never trusted
    var host = m[3].toLowerCase();
    if (scheme === "https" && /:443$/.test(host))
        host = host.slice(0, -4);
    if (scheme === "http" && /:80$/.test(host))
        host = host.slice(0, -3);
    return scheme + "://" + host;
}

function isWeb(url) {
    var o = origin(url);
    return o.indexOf("https://") === 0 || o.indexOf("http://") === 0;
}

// "stay", "browser" or "refuse".
function decide(url, allowed) {
    if (!isWeb(url))
        return "refuse";
    var o = origin(url);
    for (var i = 0; i < allowed.length; i++) {
        if (origin(allowed[i]) === o)
            return "stay";
    }
    return "browser";
}

// A file saved from the chat: served by the chat itself, or built by its
// page (blob:<chat origin>/...).
function mayDownload(url, home) {
    var u = String(url);
    var h = origin(home);
    if (!h)
        return false;
    if (u.indexOf("blob:") === 0)
        return origin(u.slice(5)) === h;
    return origin(u) === h;
}

// The addresses come from the command line (for tests and other servers):
//   --url=<community>  --account=<account site>
// Plain http only on the loopback, like the servers themselves.
function setting(args, name, fallback) {
    var key = "--" + name + "=";
    for (var i = 0; i < args.length; i++) {
        if (String(args[i]).indexOf(key) === 0) {
            var v = String(args[i]).slice(key.length).replace(/\/+$/, "");
            var o = origin(v);
            if (o.indexOf("https://") === 0 || /^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$/.test(o))
                return v;
        }
    }
    return fallback;
}
