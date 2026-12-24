type Uint8ArrayWithFromBase64 = Uint8ArrayConstructor & {
  fromBase64?: (input: string) => Uint8Array;
};

export function b64ToBytes(s: string): Uint8Array {
  const ctor = Uint8Array as Uint8ArrayWithFromBase64;
  if (typeof ctor.fromBase64 === "function") {
    return ctor.fromBase64(s);
  }
  const bin = atob(s);
  const len = bin.length;
  const out = new Uint8Array(len);
  for (let i = 0; i < len; i++) out[i] = bin.charCodeAt(i);
  return out;
}
