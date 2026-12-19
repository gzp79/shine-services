import { describe, expect, it } from 'vitest';
import { StableHasher, parseHash, uuidBytes } from './stable-hash';

// The numbers are those of the Rust tests of `StableHasher` (`crates/shine-game/tests/replica/hash.rs`).
describe('StableHasher', () => {
    it('matches the FNV-1a reference vectors', () => {
        const hasher = new StableHasher();
        expect(hasher.finish()).toBe(0xcbf29ce484222325n);
        hasher.write(new TextEncoder().encode('a'));
        expect(hasher.finish()).toBe(0xaf63dc4c8601ec8cn);
    });

    it('hashes the primitive types like the Rust implementation', () => {
        const str = new StableHasher();
        str.writeStr('hi');
        expect(str.finish()).toBe(11276750491067093148n);

        const int = new StableHasher();
        int.writeU64(42);
        expect(int.finish()).toBe(18391255480883862255n);

        const uuid = new StableHasher();
        uuid.writeUuid('00000000-0000-0000-0000-000000000009');
        expect(uuid.finish()).toBe(9808882566051098698n);
    });

    it('writes numbers little endian, signed numbers as their two complement', () => {
        const a = new StableHasher();
        a.writeI64(-1);
        const b = new StableHasher();
        b.writeU64(0xffffffffffffffffn);
        const c = new StableHasher();
        c.write([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
        expect(a.finish()).toBe(b.finish());
        expect(a.finish()).toBe(c.finish());
    });

    it('hashes a string by its UTF-8 bytes', () => {
        const text = new StableHasher();
        text.writeStr('héllo');
        const bytes = new StableHasher();
        bytes.writeU64(6);
        bytes.write([0x68, 0xc3, 0xa9, 0x6c, 0x6c, 0x6f]);
        expect(text.finish()).toBe(bytes.finish());
    });

    it('takes a uuid as text or as bytes', () => {
        const id = '12345678-9abc-def0-1234-56789abcdef0';
        const fromText = new StableHasher();
        fromText.writeUuid(id);
        const fromBytes = new StableHasher();
        fromBytes.writeUuid(uuidBytes(id));
        expect(fromText.finish()).toBe(fromBytes.finish());
        expect(() => uuidBytes('nope')).toThrow('invalid uuid');
    });
});

describe('parseHash', () => {
    it('reads the hex text of the wire', () => {
        expect(parseHash('00000000000000ff')).toBe(255n);
        expect(parseHash('ffffffffffffffff')).toBe(0xffffffffffffffffn);
    });

    it('refuses anything else', () => {
        for (const text of ['', 'xyz', '1ffffffffffffffff', null, 12]) expect(parseHash(text)).toBeNull();
    });
});
