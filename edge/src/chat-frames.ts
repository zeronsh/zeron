import { textDecoder, textEncoder } from "./blobs";

export const FRAME = {
  hello: 0x01,
  rowsReq: 0x03,
  push: 0x06,
  presence: 0x08,
  probe: 0x09,

  state: 0x02,
  row: 0x04,
  rowsDone: 0x05,
  ack: 0x07,
  probeOk: 0x0a,
  error: 0x0b,

  relay: 0x0c,
  announce: 0x0d,
  syncReq: 0x0e,
  syncData: 0x0f,
  enqueue: 0x10,
  queued: 0x11,
  queueReq: 0x12,
  queueDone: 0x13,
  delivered: 0x14,
  legacyPeer: 0x15,

  commentPost: 0x16,
  commentEvent: 0x17,
  commentsSync: 0x18
} as const;

export const RELAY_FRAME_TYPES: ReadonlySet<number> = new Set([
  FRAME.relay,
  FRAME.announce,
  FRAME.syncReq,
  FRAME.syncData,
  FRAME.enqueue,
  FRAME.queued,
  FRAME.queueReq,
  FRAME.queueDone,
  FRAME.delivered,
  FRAME.legacyPeer
]);

export type FrameType = (typeof FRAME)[keyof typeof FRAME];

export interface Frame {
  type: FrameType;
  header: Record<string, unknown>;
  payload: Uint8Array;
}

export const MAX_HEADER_BYTES = 4096;

const KNOWN_TYPES = new Set<number>(Object.values(FRAME));

export const encodeFrame = (
  type: FrameType,
  header: Record<string, unknown>,
  payload?: Uint8Array
): Uint8Array => {
  const headerBytes = textEncoder.encode(JSON.stringify(header));
  const payloadLen = payload?.length ?? 0;
  const out = new Uint8Array(5 + headerBytes.length + payloadLen);
  out[0] = type;
  new DataView(out.buffer).setUint32(1, headerBytes.length, true);
  out.set(headerBytes, 5);
  if (payload) out.set(payload, 5 + headerBytes.length);
  return out;
};

export const decodeFrame = (bytes: Uint8Array): Frame | undefined => {
  if (bytes.length < 5) return undefined;
  const type = bytes[0]!;
  if (!KNOWN_TYPES.has(type)) return undefined;
  const headerLen = new DataView(bytes.buffer, bytes.byteOffset).getUint32(1, true);
  if (headerLen > MAX_HEADER_BYTES || 5 + headerLen > bytes.length) return undefined;
  let header: unknown;
  try {
    header = JSON.parse(textDecoder.decode(bytes.subarray(5, 5 + headerLen)));
  } catch {
    return undefined;
  }
  if (typeof header !== "object" || header === null || Array.isArray(header)) return undefined;
  return {
    type: type as FrameType,
    header: header as Record<string, unknown>,
    payload: bytes.subarray(5 + headerLen)
  };
};
