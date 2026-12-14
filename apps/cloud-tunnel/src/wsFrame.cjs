'use strict';

const crypto = require('node:crypto');
const EventEmitter = require('node:events');

const WS_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';
const MAX_FRAME_BYTES = 1024 * 1024; // 1 MiB hard ceiling

function computeAcceptKey(secKey) {
    return crypto.createHash('sha1').update(String(secKey || '') + WS_GUID).digest('base64');
}

function encodeFrame(opcode, payloadBuf, mask = false) {
    const data = Buffer.isBuffer(payloadBuf) ? payloadBuf : Buffer.from(String(payloadBuf || ''), 'utf8');
    const len = data.length;
    let headerLen = 2;
    if (len >= 126 && len < 65536) headerLen += 2;
    else if (len >= 65536) headerLen += 8;
    if (mask) headerLen += 4;

    const out = Buffer.allocUnsafe(headerLen + len);
    out[0] = 0x80 | (opcode & 0x0f);
    let offset = 2;
    if (len < 126) {
        out[1] = (mask ? 0x80 : 0) | len;
    } else if (len < 65536) {
        out[1] = (mask ? 0x80 : 0) | 126;
        out.writeUInt16BE(len, 2);
        offset = 4;
    } else {
        out[1] = (mask ? 0x80 : 0) | 127;
        out.writeBigUInt64BE(BigInt(len), 2);
        offset = 10;
    }
    if (mask) {
        const maskKey = crypto.randomBytes(4);
        maskKey.copy(out, offset);
        offset += 4;
        for (let i = 0; i < len; i += 1) {
            out[offset + i] = data[i] ^ maskKey[i & 3];
        }
    } else {
        data.copy(out, offset);
    }
    return out;
}

class WsSocket extends EventEmitter {
    constructor(socket, { isClient = false, maxPayloadBytes = MAX_FRAME_BYTES } = {}) {
        super();
        this.socket = socket;
        this.isClient = isClient;
        this.maxPayloadBytes = maxPayloadBytes;
        this.closed = false;
        this._buf = Buffer.alloc(0);

        socket.on('data', (chunk) => this._onData(chunk));
        socket.on('close', () => {
            if (!this.closed) {
                this.closed = true;
                this.emit('close');
            }
        });
        socket.on('error', (err) => {
            this.emit('error', err);
        });
    }

    sendText(text) {
        if (this.closed || this.socket.destroyed) return false;
        return this.socket.write(encodeFrame(0x1, Buffer.from(String(text), 'utf8'), this.isClient));
    }

    ping() {
        if (this.closed || this.socket.destroyed) return false;
        return this.socket.write(encodeFrame(0x9, Buffer.alloc(0), this.isClient));
    }

    close(code = 1000) {
        if (this.closed) return;
        this.closed = true;
        try {
            const body = Buffer.alloc(2);
            body.writeUInt16BE(code, 0);
            this.socket.write(encodeFrame(0x8, body, this.isClient));
            this.socket.end();
        } catch {
            try { this.socket.destroy(); } catch { /* ignore */ }
        }
        this.emit('close');
    }

    _onData(chunk) {
        if (this.closed) return;
        this._buf = Buffer.concat([this._buf, chunk]);
        while (this._buf.length >= 2) {
            const b0 = this._buf[0];
            const b1 = this._buf[1];
            const opcode = b0 & 0x0f;
            const masked = (b1 & 0x80) !== 0;
            let len = b1 & 0x7f;
            let offset = 2;
            if (len === 126) {
                if (this._buf.length < 4) return;
                len = this._buf.readUInt16BE(2);
                offset = 4;
            } else if (len === 127) {
                if (this._buf.length < 10) return;
                const bigLen = this._buf.readBigUInt64BE(2);
                if (bigLen > BigInt(this.maxPayloadBytes)) {
                    this.close(1009);
                    return;
                }
                len = Number(bigLen);
                offset = 10;
            }
            if (len > this.maxPayloadBytes) {
                this.close(1009);
                return;
            }
            const maskLen = masked ? 4 : 0;
            if (this._buf.length < offset + maskLen + len) return;

            let payload;
            if (masked) {
                const maskKey = this._buf.subarray(offset, offset + 4);
                const raw = this._buf.subarray(offset + 4, offset + 4 + len);
                payload = Buffer.allocUnsafe(len);
                for (let i = 0; i < len; i += 1) {
                    payload[i] = raw[i] ^ maskKey[i & 3];
                }
            } else {
                payload = Buffer.from(this._buf.subarray(offset, offset + len));
            }
            this._buf = this._buf.subarray(offset + maskLen + len);

            if (opcode === 0x1) {
                this.emit('message', payload.toString('utf8'));
            } else if (opcode === 0x8) {
                this.close(1000);
                return;
            } else if (opcode === 0x9) {
                if (!this.closed && !this.socket.destroyed) {
                    this.socket.write(encodeFrame(0xA, payload, this.isClient));
                }
            } else if (opcode === 0xA) {
                this.emit('pong');
            }
        }
    }
}

module.exports = {
    MAX_FRAME_BYTES,
    computeAcceptKey,
    encodeFrame,
    WsSocket,
};
