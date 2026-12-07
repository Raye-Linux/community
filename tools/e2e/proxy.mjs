// Same-origin front for the bench, like nginx in production:
// /cinny/ static files, /_matrix/ -> Tuwunel, /api/ and /auth/ -> raye-community (with WebSockets).
import http from 'node:http';
import net from 'node:net';
import fs from 'node:fs';
import path from 'node:path';

const [, , port, distDir, matrixPort, communityPort] = process.argv;
const types = { '.js': 'text/javascript', '.mjs': 'text/javascript', '.css': 'text/css', '.html': 'text/html', '.json': 'application/json', '.png': 'image/png', '.svg': 'image/svg+xml', '.wasm': 'application/wasm', '.wav': 'audio/wav', '.woff2': 'font/woff2' };

function upstream(url) {
  if (url.startsWith('/_matrix/')) return Number(matrixPort);
  if (url.startsWith('/api/') || url.startsWith('/auth/')) return Number(communityPort);
  return 0;
}

const server = http.createServer((req, res) => {
  const up = upstream(req.url);
  if (up) {
    const p = http.request({ host: '127.0.0.1', port: up, path: req.url, method: req.method, headers: req.headers }, (r) => {
      res.writeHead(r.statusCode, r.headers);
      r.pipe(res);
    });
    p.on('error', () => res.writeHead(502).end());
    req.pipe(p);
    return;
  }
  if (req.url === '/' || req.url === '/cinny') return res.writeHead(302, { Location: '/cinny/' }).end();
  const rel = decodeURIComponent(req.url.split('?')[0].replace(/^\/cinny\/?/, '')) || 'index.html';
  let file = path.join(distDir, rel);
  if (!file.startsWith(distDir) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) file = path.join(distDir, 'index.html');
  res.writeHead(200, { 'Content-Type': types[path.extname(file)] || 'application/octet-stream', 'Cache-Control': 'no-cache' });
  fs.createReadStream(file).pipe(res);
});

server.on('upgrade', (req, socket, head) => {
  const up = upstream(req.url);
  if (!up) return socket.destroy();
  const conn = net.connect(up, '127.0.0.1', () => {
    const lines = [`${req.method} ${req.url} HTTP/1.1`];
    for (let i = 0; i < req.rawHeaders.length; i += 2) lines.push(`${req.rawHeaders[i]}: ${req.rawHeaders[i + 1]}`);
    conn.write(lines.join('\r\n') + '\r\n\r\n');
    if (head.length) conn.write(head);
    socket.pipe(conn).pipe(socket);
  });
  conn.on('error', () => socket.destroy());
  socket.on('error', () => conn.destroy());
});

server.listen(Number(port), '127.0.0.1', () => console.log(`proxy on ${port}`));
