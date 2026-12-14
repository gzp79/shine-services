const PRIME_LOW = 0x1b3;
const TWO_POW_32 = 0x100000000;
const OFFSET_HIGH = 0xcbf29ce4;
const OFFSET_LOW = 0x84222325;

const textEncoder = new TextEncoder();

// 64-bit FNV-1a with the same byte encoding as the Rust `StableHasher` (`shine-game::replica`): numbers are
// little endian, a string is its UTF-8 length as u64 and then its bytes. A state is hashed the same way on the
// server and here, so the checkpoints of the server can be compared with the replayed state.
//
// The 64-bit state is kept as two 32-bit halves: the FNV prime is 2^40 + 0x1b3, so a step needs only
// number arithmetic, no BigInt per byte.
export class StableHasher {
    private high = OFFSET_HIGH;
    private low = OFFSET_LOW;

    write(bytes: ArrayLike<number>): void {
        for (let i = 0; i < bytes.length; i++) this.mix(bytes[i] ?? 0);
    }

    writeU8(value: number): void {
        this.mix(value & 0xff);
    }

    writeBool(value: boolean): void {
        this.mix(value ? 1 : 0);
    }

    // `value` is a non-negative integer below 2^64.
    writeU64(value: bigint | number): void {
        let rest = BigInt.asUintN(64, BigInt(value));
        for (let i = 0; i < 8; i++) {
            this.mix(Number(rest & 0xffn));
            rest >>= 8n;
        }
    }

    writeI64(value: bigint | number): void {
        this.writeU64(BigInt.asUintN(64, BigInt(value)));
    }

    // The length in bytes as u64, then the UTF-8 bytes.
    writeStr(value: string): void {
        const bytes = textEncoder.encode(value);
        this.writeU64(bytes.length);
        this.write(bytes);
    }

    // The 16 bytes of a uuid, given as bytes or as its text form.
    writeUuid(value: string | ArrayLike<number>): void {
        this.write(typeof value === 'string' ? uuidBytes(value) : value);
    }

    finish(): bigint {
        return (BigInt(this.high) << 32n) | BigInt(this.low);
    }

    private mix(byte: number): void {
        const x = (this.low ^ byte) >>> 0;
        const product = x * PRIME_LOW;
        const carry = Math.floor(product / TWO_POW_32);
        // x * 2^40 keeps only the low 24 bits of x, shifted into the high half.
        this.high = (this.high * PRIME_LOW + carry + (x & 0xffffff) * 256) >>> 0;
        this.low = product >>> 0;
    }
}

export function uuidBytes(uuid: string): number[] {
    const hex = uuid.split('-').join('');
    if (!/^[0-9a-fA-F]{32}$/.test(hex)) throw new Error(`invalid uuid: ${uuid}`);
    return Array.from({ length: 16 }, (_, i) => parseInt(hex.slice(i * 2, i * 2 + 2), 16));
}

// How the server writes a hash on the wire: 16 hex digits.
export function parseHash(text: unknown): bigint | null {
    return typeof text === 'string' && /^[0-9a-fA-F]{1,16}$/.test(text) ? BigInt(`0x${text}`) : null;
}
