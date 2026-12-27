//! Pure-Rust Dalvik DEX `035` synthesizer for a minimal headless `android.app.Fragment`
//! (`digital.ventral.ips.rust.PickerFragment`) loaded at runtime via
//! `dalvik.system.InMemoryDexClassLoader` + JNI `RegisterNatives`.
//!
//! Zero `.java` or `.kt` files, zero `javac`/`d8`/Gradle build steps, and zero `.dex` files
//! packaged in the APK (`android:hasCode="false"`). Enables `Intent.ACTION_OPEN_DOCUMENT`
//! single-tap and multi-file selection by receiving `Fragment.onActivityResult` directly in Rust.

const DEX_MAGIC: [u8; 8] = *b"dex\n035\0";
const ENDIAN_CONSTANT: u32 = 0x1234_5678;
const NO_INDEX: u32 = 0xffff_ffff;

const ACC_PUBLIC: u32 = 0x0001;
const ACC_PRIVATE: u32 = 0x0002;
const ACC_STATIC: u32 = 0x0008;
const ACC_FINAL: u32 = 0x0010;
const ACC_NATIVE: u32 = 0x0100;
const ACC_CONSTRUCTOR: u32 = 0x1_0000;

const TYPE_HEADER_ITEM: u16 = 0x0000;
const TYPE_STRING_ID_ITEM: u16 = 0x0001;
const TYPE_TYPE_ID_ITEM: u16 = 0x0002;
const TYPE_PROTO_ID_ITEM: u16 = 0x0003;
const TYPE_METHOD_ID_ITEM: u16 = 0x0005;
const TYPE_CLASS_DEF_ITEM: u16 = 0x0006;
const TYPE_MAP_LIST: u16 = 0x1000;
const TYPE_TYPE_LIST: u16 = 0x1001;
const TYPE_CLASS_DATA_ITEM: u16 = 0x2000;
const TYPE_CODE_ITEM: u16 = 0x2001;
const TYPE_STRING_DATA_ITEM: u16 = 0x2002;

pub const PICKER_FRAGMENT_CLASS_SLASH: &str = "digital/ventral/ips/rust/PickerFragment";
pub const PICKER_FRAGMENT_CLASS_DOT: &str = "digital.ventral.ips.rust.PickerFragment";

fn write_uleb128(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7f) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn align4(out: &mut Vec<u8>) {
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// Pure-Rust RFC 1950 Adler-32 checksum used in DEX header `[8..12]`.
fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

/// Pure-Rust FIPS 180-4 SHA-1 digest used exclusively for the non-cryptographic DEX header
/// `signature` field `[12..32]` required by Android's `DexFileVerifier`.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xefcd_ab89;
    let mut h2: u32 = 0x98ba_dcfe;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xc3d2_e1f0;

    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Synthesizes a complete, verified Dalvik `.dex` image defining:
///
/// ```text
/// package digital.ventral.ips.rust;
/// public final class PickerFragment extends android.app.Fragment implements java.lang.Runnable {
///     public PickerFragment() { super(); }
///     private static native void nativeOnPickerResult(int req, int res, android.content.Intent data);
///     private static native void nativeRunOnUiThread();
///     @Override public void onActivityResult(int req, int res, android.content.Intent data) {
///         nativeOnPickerResult(req, res, data);
///     }
///     @Override public void run() {
///         nativeRunOnUiThread();
///     }
/// }
/// ```
pub fn build_picker_fragment_dex() -> Vec<u8> {
    // 1. Lexicographically sorted ASCII strings (UTF-16 order == ASCII byte order).
    let strings: [&str; 12] = [
        "<init>",                                    // 0
        "I",                                         // 1
        "Landroid/app/Fragment;",                    // 2
        "Landroid/content/Intent;",                  // 3
        "Ldigital/ventral/ips/rust/PickerFragment;", // 4
        "Ljava/lang/Runnable;",                      // 5
        "V",                                         // 6
        "VIIL",                                      // 7
        "nativeOnPickerResult",                      // 8
        "nativeRunOnUiThread",                       // 9
        "onActivityResult",                          // 10
        "run",                                       // 11
    ];
    debug_assert!(strings.windows(2).all(|w| w[0] < w[1]));

    // 2. Sorted type_ids (indices into `strings`, strictly ascending):
    // type 0 -> string 1 ("I")
    // type 1 -> string 2 ("Landroid/app/Fragment;")
    // type 2 -> string 3 ("Landroid/content/Intent;")
    // type 3 -> string 4 ("Ldigital/ventral/ips/rust/PickerFragment;")
    // type 4 -> string 5 ("Ljava/lang/Runnable;")
    // type 5 -> string 6 ("V")
    let type_string_idxs: [u32; 6] = [1, 2, 3, 4, 5, 6];

    // 3. Sorted proto_ids (sorted by return_type_idx, then parameter type_idx list):
    // proto 0: ()V                       -> shorty=string 6 ("V"),    ret=type 5 ("V"), params=none (0)
    // proto 1: (IILandroid/content/Intent;)V -> shorty=string 7 ("VIIL"), ret=type 5 ("V"), params=[type 0, type 0, type 2]

    // 4. Sorted method_ids (sorted by class_idx, then name_idx, then proto_idx):
    // method 0: Landroid/app/Fragment;.<init>:()V                              -> (type 1, string 0, proto 0)
    // method 1: Ldigital/ventral/ips/rust/PickerFragment;.<init>:()V           -> (type 3, string 0, proto 0)
    // method 2: Ldigital/ventral/ips/rust/PickerFragment;.nativeOnPickerResult -> (type 3, string 8, proto 1)
    // method 3: Ldigital/ventral/ips/rust/PickerFragment;.nativeRunOnUiThread  -> (type 3, string 9, proto 0)
    // method 4: Ldigital/ventral/ips/rust/PickerFragment;.onActivityResult     -> (type 3, string 10, proto 1)
    // method 5: Ldigital/ventral/ips/rust/PickerFragment;.run                  -> (type 3, string 11, proto 0)
    let methods: [(u16, u16, u16); 6] = [
        (1, 0, 0),  // 0: Fragment.<init>()V
        (3, 0, 0),  // 1: PickerFragment.<init>()V
        (3, 8, 1),  // 2: PickerFragment.nativeOnPickerResult(IILIntent;)V
        (3, 9, 0),  // 3: PickerFragment.nativeRunOnUiThread()V
        (3, 10, 1), // 4: PickerFragment.onActivityResult(IILIntent;)V
        (3, 11, 0), // 5: PickerFragment.run()V
    ];

    // Fixed index-table layout:
    // header:      0x00 .. 0x70 (112 B)
    // string_ids:  0x70 .. 0xa0 (12 * 4 = 48 B)
    // type_ids:    0xa0 .. 0xb8 (6 * 4 = 24 B)
    // proto_ids:   0xb8 .. 0xd0 (2 * 12 = 24 B)
    // method_ids:  0xd0 .. 0x100 (6 * 8 = 48 B)
    // class_defs:  0x100 .. 0x120 (1 * 32 = 32 B)
    // data_off:    0x120
    let header_size: u32 = 0x70;
    let string_ids_off: u32 = 0x70;
    let type_ids_off: u32 = string_ids_off + (strings.len() as u32) * 4;
    let proto_ids_off: u32 = type_ids_off + (type_string_idxs.len() as u32) * 4;
    let method_ids_off: u32 = proto_ids_off + 2 * 12;
    let class_defs_off: u32 = method_ids_off + (methods.len() as u32) * 8;
    let data_off: u32 = class_defs_off + 32;

    let mut buf = vec![0u8; data_off as usize];

    // --- Data section 1: TYPE_TYPE_LIST (count = 2, 4-byte aligned) ---
    let type_lists_off = buf.len() as u32;
    // type_list #0: proto 1 parameters `(IILandroid/content/Intent;)` -> [0, 0, 2]
    let proto1_params_off = buf.len() as u32;
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    align4(&mut buf);

    // type_list #1: PickerFragment interfaces `[Ljava/lang/Runnable;]` -> [4]
    let interfaces_off = buf.len() as u32;
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&4u16.to_le_bytes());
    align4(&mut buf);

    // --- Data section 2: TYPE_CODE_ITEM (count = 3, 4-byte aligned) ---
    let code_items_off = buf.len() as u32;

    // code_item #0: PickerFragment.<init>()V
    // invoke-direct {v0}, Landroid/app/Fragment;-><init>()V (method 0); return-void
    let code_init_off = buf.len() as u32;
    buf.extend_from_slice(&1u16.to_le_bytes()); // registers_size = 1
    buf.extend_from_slice(&1u16.to_le_bytes()); // ins_size = 1
    buf.extend_from_slice(&1u16.to_le_bytes()); // outs_size = 1
    buf.extend_from_slice(&0u16.to_le_bytes()); // tries_size = 0
    buf.extend_from_slice(&0u32.to_le_bytes()); // debug_info_off = 0
    buf.extend_from_slice(&4u32.to_le_bytes()); // insns_size = 4 code units
    buf.extend_from_slice(&0x1070u16.to_le_bytes()); // invoke-direct (argc=1)
    buf.extend_from_slice(&0x0000u16.to_le_bytes()); // method_idx = 0
    buf.extend_from_slice(&0x0000u16.to_le_bytes()); // arg C = v0
    buf.extend_from_slice(&0x000eu16.to_le_bytes()); // return-void
    align4(&mut buf);

    // code_item #1: PickerFragment.onActivityResult(IILandroid/content/Intent;)V
    // invoke-static {v1, v2, v3}, PickerFragment.nativeOnPickerResult (method 2); return-void
    let code_on_result_off = buf.len() as u32;
    buf.extend_from_slice(&4u16.to_le_bytes()); // registers_size = 4 (v0=this, v1..v3=args)
    buf.extend_from_slice(&4u16.to_le_bytes()); // ins_size = 4
    buf.extend_from_slice(&3u16.to_le_bytes()); // outs_size = 3
    buf.extend_from_slice(&0u16.to_le_bytes()); // tries_size = 0
    buf.extend_from_slice(&0u32.to_le_bytes()); // debug_info_off = 0
    buf.extend_from_slice(&4u32.to_le_bytes()); // insns_size = 4 code units
    buf.extend_from_slice(&0x3071u16.to_le_bytes()); // invoke-static (argc=3)
    buf.extend_from_slice(&0x0002u16.to_le_bytes()); // method_idx = 2
    buf.extend_from_slice(&0x0321u16.to_le_bytes()); // args: C=v1, D=v2, E=v3
    buf.extend_from_slice(&0x000eu16.to_le_bytes()); // return-void
    align4(&mut buf);

    // code_item #2: PickerFragment.run()V
    // invoke-static {}, PickerFragment.nativeRunOnUiThread (method 3); return-void
    let code_run_off = buf.len() as u32;
    buf.extend_from_slice(&1u16.to_le_bytes()); // registers_size = 1 (v0=this)
    buf.extend_from_slice(&1u16.to_le_bytes()); // ins_size = 1
    buf.extend_from_slice(&0u16.to_le_bytes()); // outs_size = 0
    buf.extend_from_slice(&0u16.to_le_bytes()); // tries_size = 0
    buf.extend_from_slice(&0u32.to_le_bytes()); // debug_info_off = 0
    buf.extend_from_slice(&4u32.to_le_bytes()); // insns_size = 4 code units
    buf.extend_from_slice(&0x0071u16.to_le_bytes()); // invoke-static (argc=0)
    buf.extend_from_slice(&0x0003u16.to_le_bytes()); // method_idx = 3
    buf.extend_from_slice(&0x0000u16.to_le_bytes()); // no args
    buf.extend_from_slice(&0x000eu16.to_le_bytes()); // return-void
    align4(&mut buf);

    // --- Data section 3: TYPE_STRING_DATA_ITEM (count = 12, 1-byte aligned) ---
    let string_data_first_off = buf.len() as u32;
    let mut string_data_offs = Vec::with_capacity(strings.len());
    for s in &strings {
        string_data_offs.push(buf.len() as u32);
        // Pure ASCII: UTF-16 code-unit length == byte length.
        write_uleb128(&mut buf, s.len() as u32);
        buf.extend_from_slice(s.as_bytes());
        buf.push(0); // MUTF-8 NUL terminator
    }

    // --- Data section 4: TYPE_CLASS_DATA_ITEM (count = 1, 1-byte aligned) ---
    let class_data_off = buf.len() as u32;
    write_uleb128(&mut buf, 0); // static_fields_size = 0
    write_uleb128(&mut buf, 0); // instance_fields_size = 0
    write_uleb128(&mut buf, 3); // direct_methods_size = 3
    write_uleb128(&mut buf, 2); // virtual_methods_size = 2

    // Direct method #0: method_idx = 1 (<init>), delta = 1
    write_uleb128(&mut buf, 1);
    write_uleb128(&mut buf, ACC_PUBLIC | ACC_CONSTRUCTOR);
    write_uleb128(&mut buf, code_init_off);

    // Direct method #1: method_idx = 2 (nativeOnPickerResult), delta = 1
    write_uleb128(&mut buf, 1);
    write_uleb128(&mut buf, ACC_PRIVATE | ACC_STATIC | ACC_NATIVE);
    write_uleb128(&mut buf, 0);

    // Direct method #2: method_idx = 3 (nativeRunOnUiThread), delta = 1
    write_uleb128(&mut buf, 1);
    write_uleb128(&mut buf, ACC_PRIVATE | ACC_STATIC | ACC_NATIVE);
    write_uleb128(&mut buf, 0);

    // Virtual method #0: method_idx = 4 (onActivityResult), delta = 4
    write_uleb128(&mut buf, 4);
    write_uleb128(&mut buf, ACC_PUBLIC);
    write_uleb128(&mut buf, code_on_result_off);

    // Virtual method #1: method_idx = 5 (run), delta = 1
    write_uleb128(&mut buf, 1);
    write_uleb128(&mut buf, ACC_PUBLIC);
    write_uleb128(&mut buf, code_run_off);

    // --- Data section 5: TYPE_MAP_LIST (count = 1, 4-byte aligned) ---
    align4(&mut buf);
    let map_off = buf.len() as u32;
    let map_entries: [(u16, u32, u32); 11] = [
        (TYPE_HEADER_ITEM, 1, 0),
        (TYPE_STRING_ID_ITEM, strings.len() as u32, string_ids_off),
        (
            TYPE_TYPE_ID_ITEM,
            type_string_idxs.len() as u32,
            type_ids_off,
        ),
        (TYPE_PROTO_ID_ITEM, 2, proto_ids_off),
        (TYPE_METHOD_ID_ITEM, methods.len() as u32, method_ids_off),
        (TYPE_CLASS_DEF_ITEM, 1, class_defs_off),
        (TYPE_TYPE_LIST, 2, type_lists_off),
        (TYPE_CODE_ITEM, 3, code_items_off),
        (
            TYPE_STRING_DATA_ITEM,
            strings.len() as u32,
            string_data_first_off,
        ),
        (TYPE_CLASS_DATA_ITEM, 1, class_data_off),
        (TYPE_MAP_LIST, 1, map_off),
    ];
    buf.extend_from_slice(&(map_entries.len() as u32).to_le_bytes());
    for (ty, sz, off) in map_entries {
        buf.extend_from_slice(&ty.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // unused
        buf.extend_from_slice(&sz.to_le_bytes());
        buf.extend_from_slice(&off.to_le_bytes());
    }
    align4(&mut buf);

    let file_size = buf.len() as u32;
    let data_size = file_size - data_off;

    // --- Populate fixed index tables ---
    // string_ids
    for (i, &off) in string_data_offs.iter().enumerate() {
        let pos = (string_ids_off as usize) + i * 4;
        buf[pos..pos + 4].copy_from_slice(&off.to_le_bytes());
    }

    // type_ids
    for (i, &s_idx) in type_string_idxs.iter().enumerate() {
        let pos = (type_ids_off as usize) + i * 4;
        buf[pos..pos + 4].copy_from_slice(&s_idx.to_le_bytes());
    }

    // proto_ids
    // proto 0: ()V -> shorty=6, return_type=5, parameters_off=0
    {
        let pos = proto_ids_off as usize;
        buf[pos..pos + 4].copy_from_slice(&6u32.to_le_bytes());
        buf[pos + 4..pos + 8].copy_from_slice(&5u32.to_le_bytes());
        buf[pos + 8..pos + 12].copy_from_slice(&0u32.to_le_bytes());
    }
    // proto 1: (IILandroid/content/Intent;)V -> shorty=7, return_type=5, parameters_off=proto1_params_off
    {
        let pos = (proto_ids_off as usize) + 12;
        buf[pos..pos + 4].copy_from_slice(&7u32.to_le_bytes());
        buf[pos + 4..pos + 8].copy_from_slice(&5u32.to_le_bytes());
        buf[pos + 8..pos + 12].copy_from_slice(&proto1_params_off.to_le_bytes());
    }

    // method_ids
    for (i, &(cls, name, proto)) in methods.iter().enumerate() {
        let pos = (method_ids_off as usize) + i * 8;
        buf[pos..pos + 2].copy_from_slice(&cls.to_le_bytes());
        buf[pos + 2..pos + 4].copy_from_slice(&proto.to_le_bytes());
        buf[pos + 4..pos + 8].copy_from_slice(&u32::from(name).to_le_bytes());
    }

    // class_def_item (1 class: PickerFragment)
    {
        let pos = class_defs_off as usize;
        buf[pos..pos + 4].copy_from_slice(&3u32.to_le_bytes()); // class_idx = type 3
        buf[pos + 4..pos + 8].copy_from_slice(&(ACC_PUBLIC | ACC_FINAL).to_le_bytes());
        buf[pos + 8..pos + 12].copy_from_slice(&1u32.to_le_bytes()); // superclass_idx = type 1 (Fragment)
        buf[pos + 12..pos + 16].copy_from_slice(&interfaces_off.to_le_bytes());
        buf[pos + 16..pos + 20].copy_from_slice(&NO_INDEX.to_le_bytes()); // source_file_idx
        buf[pos + 20..pos + 24].copy_from_slice(&0u32.to_le_bytes()); // annotations_off
        buf[pos + 24..pos + 28].copy_from_slice(&class_data_off.to_le_bytes());
        buf[pos + 28..pos + 32].copy_from_slice(&0u32.to_le_bytes()); // static_values_off
    }

    // --- Populate 112-byte DEX header ---
    buf[0..8].copy_from_slice(&DEX_MAGIC);
    // [8..12] checksum & [12..32] SHA-1 filled last
    buf[32..36].copy_from_slice(&file_size.to_le_bytes());
    buf[36..40].copy_from_slice(&header_size.to_le_bytes());
    buf[40..44].copy_from_slice(&ENDIAN_CONSTANT.to_le_bytes());
    buf[44..48].copy_from_slice(&0u32.to_le_bytes()); // link_size
    buf[48..52].copy_from_slice(&0u32.to_le_bytes()); // link_off
    buf[52..56].copy_from_slice(&map_off.to_le_bytes());
    buf[56..60].copy_from_slice(&(strings.len() as u32).to_le_bytes());
    buf[60..64].copy_from_slice(&string_ids_off.to_le_bytes());
    buf[64..68].copy_from_slice(&(type_string_idxs.len() as u32).to_le_bytes());
    buf[68..72].copy_from_slice(&type_ids_off.to_le_bytes());
    buf[72..76].copy_from_slice(&2u32.to_le_bytes()); // proto_ids_size
    buf[76..80].copy_from_slice(&proto_ids_off.to_le_bytes());
    buf[80..84].copy_from_slice(&0u32.to_le_bytes()); // field_ids_size
    buf[84..88].copy_from_slice(&0u32.to_le_bytes()); // field_ids_off
    buf[88..92].copy_from_slice(&(methods.len() as u32).to_le_bytes());
    buf[92..96].copy_from_slice(&method_ids_off.to_le_bytes());
    buf[96..100].copy_from_slice(&1u32.to_le_bytes()); // class_defs_size
    buf[100..104].copy_from_slice(&class_defs_off.to_le_bytes());
    buf[104..108].copy_from_slice(&data_size.to_le_bytes());
    buf[108..112].copy_from_slice(&data_off.to_le_bytes());

    let sig = sha1(&buf[32..]);
    buf[12..32].copy_from_slice(&sig);
    let csum = adler32(&buf[12..]);
    buf[8..12].copy_from_slice(&csum.to_le_bytes());

    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_and_adler32_match_known_rfc_vectors() {
        assert_eq!(
            hex::encode(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn synthesized_picker_fragment_dex_passes_header_and_dexdump_verification() {
        let dex = build_picker_fragment_dex();
        assert_eq!(&dex[0..8], b"dex\n035\0");
        assert!(dex.len() < 1024);

        let expected_csum = adler32(&dex[12..]);
        assert_eq!(
            u32::from_le_bytes([dex[8], dex[9], dex[10], dex[11]]),
            expected_csum
        );
        assert_eq!(&dex[12..32], &sha1(&dex[32..]));

        // If Android SDK `dexdump` is installed on the host, run AOSP's full DEX verifier & disassembler!
        let sdk_root = std::env::var("ANDROID_HOME").unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            format!("{home}/Android/Sdk")
        });
        let dexdump_candidates = [
            format!("{sdk_root}/build-tools/37.0.0/dexdump"),
            format!("{sdk_root}/build-tools/35.0.0/dexdump"),
            format!("{sdk_root}/build-tools/34.0.0/dexdump"),
        ];
        if let Some(dexdump) = dexdump_candidates
            .iter()
            .find(|p| std::path::Path::new(p).exists())
        {
            let tmp = tempfile::Builder::new().suffix(".dex").tempfile().unwrap();
            std::fs::write(tmp.path(), &dex).unwrap();
            let out = std::process::Command::new(dexdump)
                .args(["-d", "-f", "-h"])
                .arg(tmp.path())
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success(),
                "dexdump failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
            assert!(
                stdout.contains("Ldigital/ventral/ips/rust/PickerFragment;"),
                "unexpected dexdump stdout:\n{stdout}"
            );
            assert!(stdout.contains("onActivityResult"), "stdout:\n{stdout}");
            assert!(stdout.contains("nativeOnPickerResult"), "stdout:\n{stdout}");
            assert!(stdout.contains("nativeRunOnUiThread"), "stdout:\n{stdout}");
            assert!(stdout.contains("invoke-direct"), "stdout:\n{stdout}");
            assert!(stdout.contains("invoke-static"), "stdout:\n{stdout}");
        }
    }
}
