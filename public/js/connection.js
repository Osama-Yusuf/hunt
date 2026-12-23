// Dashboard globals: $, notify.
let ws = null;

function connectWebSocket() {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  ws = new WebSocket(`${proto}//${location.host}`);
  ws.onopen = () => { $('offlineBadge').style.display = 'none'; };

  ws.onmessage = (event) => {
    try {
      const data = JSON.parse(event.data);
      if (data.type === 'ports') connection.onPorts?.(data, true);
      if (data.type === 'source') connection.onSource?.(data);
      if (data.type?.startsWith('term-')) connection.onTerminal?.(data);
      if (data.type === 'update') connection.onUpdate?.(data);
      if (data.type === 'reaped') {
        const ports = data.reaped.map(r => ':' + r.port).join(', ');
        notify('Idle servers stopped', `Auto-killed ${data.reaped.length}: ${ports}`);
      }
    } catch {}
  };

  ws.onclose = () => {
    $('offlineBadge').style.display = '';
    connection.onLost?.();
    // Reconnect after 2s
    setTimeout(connectWebSocket, 2000);
  };

  ws.onerror = () => ws.close();
}

const connection = {
  isConnected() { return ws !== null && ws.readyState === WebSocket.OPEN; },
  send(message) {
    if (connection.isConnected()) ws.send(JSON.stringify(message));
  },
};
