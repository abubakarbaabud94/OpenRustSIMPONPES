// Stands in for Meta during the browser test, so that nothing ever reaches it.
//
// The server under test gets this address both as the Graph API
// (OPENRUSTSIMPONPES_GRAPH_URL) and as its HTTP(S) proxy. Message sends are
// answered with an id and recorded, as are the registration of a number and the
// subscription to an account (the PIN 864209 is a wrong one); a request for any other host arrives here as a
// proxy request, is recorded in `outside` and refused.
//
// Prints its port, then serves until stopped. GET /_log returns the records.

import { createServer } from 'node:http';

const log = { sent: [], registered: [], subscribed: [], outside: [], unknown: [] };

const server = createServer((request, response) => {
  let body = '';
  request.setEncoding('utf8');
  request.on('data', (chunk) => (body += chunk));
  request.on('end', () => {
    const answer = (status, json) => {
      response.writeHead(status, { 'Content-Type': 'application/json' });
      response.end(JSON.stringify(json));
    };
    // A request through a proxy names the whole URL.
    if (!request.url.startsWith('/')) {
      log.outside.push(request.url);
      answer(403, {});
    } else if (request.url === '/_log') {
      answer(200, log);
    } else if (request.method === 'POST' && /^\/v\d+\.\d+\/\d+\/messages$/.test(request.url)) {
      log.sent.push({
        path: request.url,
        authorization: request.headers.authorization,
        message: JSON.parse(body),
      });
      answer(200, { messages: [{ id: `wamid.stub-${log.sent.length}` }] });
    } else if (request.method === 'POST' && /^\/v\d+\.\d+\/\d+\/register$/.test(request.url)) {
      log.registered.push({
        path: request.url,
        authorization: request.headers.authorization,
        body: JSON.parse(body),
      });
      if (JSON.parse(body).pin === '864209') {
        answer(400, { error: { code: 133005, message: 'Two step verification PIN Mismatch' } });
      } else {
        answer(200, { success: true });
      }
    } else if (request.method === 'POST' && /^\/v\d+\.\d+\/\d+\/subscribed_apps$/.test(request.url)) {
      log.subscribed.push({
        path: request.url,
        authorization: request.headers.authorization,
        body,
      });
      answer(200, { success: true });
    } else {
      log.unknown.push(`${request.method} ${request.url}`);
      answer(404, {});
    }
  });
});

// HTTPS through a proxy starts with CONNECT.
server.on('connect', (request, socket) => {
  log.outside.push(request.url);
  socket.on('error', () => {});
  socket.end('HTTP/1.1 403 Forbidden\r\n\r\n');
});

server.listen(0, '127.0.0.1', () => console.log(server.address().port));
