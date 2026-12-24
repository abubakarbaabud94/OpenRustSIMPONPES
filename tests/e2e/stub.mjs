// Stands in for Meta during the browser test, so that nothing ever reaches it.
//
// The server under test gets this address both as the Graph API
// (OPENRUSTSIMPONPES_GRAPH_URL) and as its HTTP(S) proxy. Message sends are
// answered with an id and recorded; a request for any other host arrives here
// as a proxy request, is recorded in `outside` and refused.
//
// Prints its port, then serves until stopped. GET /_log returns the records.

import { createServer } from 'node:http';

const log = { sent: [], outside: [], unknown: [] };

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
