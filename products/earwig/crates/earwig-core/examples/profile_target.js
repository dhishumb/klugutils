// A Node program to point earwig at (see profile_target.rs):
//   earwig run --node-inspect --profile -- node crates/earwig-core/examples/profile_target.js
// or start it with `node --inspect` and use `earwig profile <pid>`.
const http = require('http');
const kept = [];
// Deliberately slow and too big for V8 to inline into its caller.
function slowChecksum(buf, rounds) {
  let h = 2166136261, a = 0, b = 1, c = 2, d = 3;
  for (let r = 0; r < rounds; r++) {
    for (let i = 0; i < buf.length; i++) {
      h ^= buf[i]; h = Math.imul(h, 16777619) >>> 0;
      a = (a + (h & 0xff)) | 0; b = (b ^ (h >>> 8)) | 0; c = Math.imul(c + a, 31) | 0; d = (d + (b ^ c)) | 0;
      if ((h & 0xffff) === 0x1234) { a = b ^ c; b = c ^ d; c = d ^ a; d = a ^ b; }
      if ((a & 0xfff) === 0x777) { h = (h + a + b + c + d) >>> 0; }
      if ((c & 0x3ff) === 0x155) { a = Math.imul(a, 7) | 0; b = Math.imul(b, 11) | 0; }
      if ((d & 0x7ff) === 0x2aa) { c = (c ^ (c >>> 13)) | 0; d = (d ^ (d << 7)) | 0; }
    }
  }
  return (h ^ a ^ b ^ c ^ d) >>> 0;
}
function growBuffer() { kept.push(new Array(8192).fill(Math.random())); }
http.createServer((q, s) => s.end('ok')).listen(0, '127.0.0.1', function () { console.log('listening on', this.address().port, 'pid', process.pid); });
const data = Buffer.alloc(64 * 1024, 3);
const end = Date.now() + (Number(process.argv[2]) || 60) * 1000;
function tick() { slowChecksum(data, 4); growBuffer(); if (Date.now() < end) setTimeout(tick, 1); else process.exit(0); }
tick();
