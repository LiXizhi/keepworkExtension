#!/usr/bin/env node
'use strict';

const { createCloudTunnelServer } = require('./server.cjs');

async function main() {
    const port = Number(process.env.PORT || 8787);
    const host = process.env.HOST || '0.0.0.0';
    const tunnel = createCloudTunnelServer();
    const addr = await tunnel.listen(port, host);
    console.log(`[cloud-tunnel] listening on http://${addr.host}:${addr.port} (blind E2EE forwarder + APNs liveactivity)`);

    const shutdown = async () => {
        await tunnel.close();
        process.exit(0);
    };
    process.on('SIGINT', shutdown);
    process.on('SIGTERM', shutdown);
}

main().catch((err) => {
    console.error(`[cloud-tunnel] fatal: ${err.message}`);
    process.exit(1);
});
