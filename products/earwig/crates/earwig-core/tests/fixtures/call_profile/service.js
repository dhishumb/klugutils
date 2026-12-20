// The Node service: 200 ms of JavaScript work per /work request, a fixed
// amount for /fixed. Each request's work is marked on stderr with its own
// wall-clock start and end (microseconds), so a test can measure how well
// earwig placed V8's samples on its clock.
//
// The work is done in the request handler itself, so its samples carry
// this name. (Not always: when V8 optimized Node's `emit` with the
// handler inlined while no profile was running, that window's profile
// names `emit` instead. The test picks a call V8 named.)
const http = require("http");

const wall_us = () => Math.round((performance.timeOrigin + performance.now()) * 1000);

function node_crunch_for_earwig(req, res) {
  let t = 0;
  if (req.url.startsWith("/work")) {
    const t0 = wall_us();
    const end = performance.now() + 200;
    while (performance.now() < end) {
      for (let i = 0; i < 500; i++) t += (i * i) % 7;
    }
    const t1 = wall_us();
    // Printed later, outside the handler: V8 takes an extra sample when
    // the console is called while profiling, which would land in the
    // handler just after the end mark.
    setTimeout(() => console.error(`crunch ${t0} ${t1}`), 50);
  } else if (req.url.startsWith("/fixed")) {
    for (let i = 0; i < 2000000; i++) t += (i * i) % 7;
  }
  const out = String(t);
  res.writeHead(200, { "content-length": Buffer.byteLength(out), connection: "close" });
  res.end(out);
}

const server = http.createServer(node_crunch_for_earwig);

server.listen(0, "127.0.0.1", () => {
  console.log(`service on ${server.address().port}`);
});
