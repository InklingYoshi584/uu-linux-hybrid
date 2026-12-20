//! Read-only checks on the exact bytes staged for Wine. Metadata alone never
//! authorizes calling a C++ entry point.
use object::{Architecture, Object, ObjectKind, read::pe::PeFile32};
use serde::Serialize;
use uu_linux_hybrid::acceleration::Engine;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Compatibility {
    pub sample_build: Option<i32>,
    pub start_verified: bool,
    pub required_imports: usize,
    pub required_exports: usize,
}

const CAPTURE: &[(&str, &str)] = &[
    ("uu_fp.dll", "uufp_close"),
    ("uu_fp.dll", "uufp_fad_e"),
    ("uu_fp.dll", "uufp_sp"),
    ("uu_fp.dll", "uufp_fad"),
    ("uu_fp.dll", "uufp_open"),
];
const ROUTE: &[(&str, &str)] = &[
    ("uu_fp.dll", "uufp_c"),
    ("uu_fp.dll", "uufp_snb"),
    ("uu_fp.dll", "uufp_getev"),
    ("uu_fp.dll", "uufp_n_e"),
    ("uu_fp.dll", "uufp_sf"),
    ("iphlpapi.dll", "InitializeUnicastIpAddressEntry"),
    ("iphlpapi.dll", "DeleteUnicastIpAddressEntry"),
    ("iphlpapi.dll", "CreateUnicastIpAddressEntry"),
    ("kernel32.dll", "OutputDebugStringA"),
];

fn check_pe(image: &[u8], exports: &[&str], imports: &[(&str, &str)]) -> Result<(), String> {
    let pe = PeFile32::parse(image).map_err(|_| "需要有效的 32 位 PE 文件")?;
    if pe.architecture() != Architecture::I386 || pe.kind() != ObjectKind::Dynamic {
        return Err("需要 x86 DLL".into());
    }
    let provided = pe.exports().map_err(|_| "PE 导出表损坏")?;
    for &name in exports {
        if !provided.iter().any(|item| {
            item.name() == name.as_bytes() && item.address() > pe.relative_address_base()
        }) {
            return Err(format!("缺少导出 {name}"));
        }
    }
    let used = pe.imports().map_err(|_| "PE 导入表损坏")?;
    for &(library, name) in imports {
        if !used.iter().any(|item| {
            item.library().eq_ignore_ascii_case(library.as_bytes())
                && item.name() == name.as_bytes()
        }) {
            return Err(format!("缺少导入 {library}!{name}"));
        }
    }
    Ok(())
}

pub(crate) fn inspect(engine: Engine, image: &[u8]) -> Result<Compatibility, String> {
    let exports: &[&str] = match engine {
        Engine::LocalProxy => &["start_local_proxy", "stop_local_proxy"],
        Engine::Tun2Proxy => &[
            "start_tun2proxy",
            "stop_tun2proxy",
            "tun2proxy_domain_hook_up",
            "tun2proxy_domain_hook_down",
        ],
    };
    let mut imports = CAPTURE.to_vec();
    if engine == Engine::Tun2Proxy {
        imports.extend_from_slice(ROUTE);
    }
    check_pe(image, exports, &imports).map_err(|reason| format!("{}：{reason}", engine.dll()))?;
    let hash: String = openssl::sha::sha256(image)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let sample = verified_sample(engine, &hash);
    let start_verified = match (engine, sample) {
        (Engine::Tun2Proxy, _) if route_fingerprint(image).as_deref() == Some(ROUTE_ABI) => true,
        (Engine::LocalProxy, Some((_, verified))) => verified,
        _ => {
            return Err(format!(
                "{} 的内部 ABI 尚未适配，已停止加载。",
                engine.dll()
            ));
        }
    };
    Ok(Compatibility {
        sample_build: sample.map(|s| s.0),
        start_verified,
        required_imports: imports.len(),
        required_exports: exports.len(),
    })
}

// 5256, 5263 and 5264 have the same mapped route implementation. Hash
// the entire file up to the trailing certificate, including section headers,
// imports, relocations and all data except the audited build metadata below.
// This is a layout identity check, not signature or file integrity verification.
const ROUTE_ABI: &str = "84e4b1560eff7fa880db92a1834911509efc4d0d7fea32c9a06bcf0470395f99";

fn route_fingerprint(image: &[u8]) -> Option<String> {
    use object::{LittleEndian as LE, pe, pod};
    let file = PeFile32::parse(image).ok()?;
    let nt = file.dos_header().nt_headers_offset() as usize;
    let cert = file.data_directory(pe::IMAGE_DIRECTORY_ENTRY_SECURITY)?;
    let end = cert.virtual_address.get(LE) as usize; // file offset, not RVA
    let size = cert.size.get(LE) as usize;
    let tail = image.get(end..)?;
    if size != tail.len()
        || size < 8
        || tail[4..8] != [0,2,2,0] // WIN_CERT_REVISION_2_0, PKCS_SIGNED_DATA
        || (u32::from_le_bytes(tail[..4].try_into().ok()?) as usize).next_multiple_of(8) != size
    {
        return None;
    }
    let mut payload = image[..end].to_vec();
    // COFF timestamp, optional header checksum and certificate length (PE32).
    for offset in [
        nt + 8,
        nt + 24 + 64,
        nt + 24 + 96 + 8 * pe::IMAGE_DIRECTORY_ENTRY_SECURITY + 4,
    ] {
        payload.get_mut(offset..offset + 4)?.fill(0);
    }
    let debug = file.data_directory(pe::IMAGE_DIRECTORY_ENTRY_DEBUG)?;
    let sections = file.section_table();
    let (start, _) = sections.pe_file_range_at(debug.virtual_address.get(LE))?;
    let entries =
        pod::slice_from_all_bytes::<pe::ImageDebugDirectory>(debug.data(image, &sections).ok()?)
            .ok()?;
    for (index, entry) in entries.iter().enumerate() {
        let stamp = start as usize + index * size_of::<pe::ImageDebugDirectory>() + 4;
        payload.get_mut(stamp..stamp + 4)?.fill(0);
        if entry.typ.get(LE) == pe::IMAGE_DEBUG_TYPE_CODEVIEW {
            let cv = entry.pointer_to_raw_data.get(LE) as usize;
            if payload.get(cv..cv + 4)? != b"RSDS" {
                return None;
            }
            payload.get_mut(cv + 4..cv + 20)?.fill(0); // PDB GUID only
        }
    }
    Some(
        openssl::sha::sha256(&payload)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

pub(crate) fn engine_build(engine: Engine, hash: &str) -> Option<i32> {
    verified_sample(engine, hash).map(|(build, _)| build)
}

// Exact sample identities support local imports and process-only diagnostic probes.
fn verified_sample(engine: Engine, hash: &str) -> Option<(i32, bool)> {
    match (engine, hash) {
        (
            Engine::LocalProxy,
            "9564b78e97af68005f72e5e866c6db4fadf4bbb027aae54d96e1edba874e5a7e",
        )
        | (Engine::Tun2Proxy, "9605c334181c198a9afb19c6a7ed140559a97404fdfbc5309d48d8e9d5690415") => {
            Some((5256, true))
        }
        (
            Engine::LocalProxy,
            "95d7db7a8f607c1d49fbb7347378628fd36670f8fb2777fe5f31c09e65f4bec6",
        ) => Some((5263, false)),
        (
            Engine::LocalProxy,
            "3970274c575284ddf4d6d3000c1a750bdfce320cd87f71bc2728b3df75089830",
        ) => Some((5265, true)),
        (Engine::Tun2Proxy, "e2135afc7017441b4481265d6f5c5fbcc935368bd488c8179349194ed31f6427") => {
            Some((5263, true))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wine::{COMPAT, TUN_ADAPTER};

    #[test]
    fn rejects_damaged_headers_executables_and_wrong_machine() {
        for data in [&[][..], &TUN_ADAPTER[..64], COMPAT] {
            assert!(check_pe(data, &[], &[]).is_err());
        }
        let mut image = TUN_ADAPTER.to_vec();
        let nt = u32::from_le_bytes(image[60..64].try_into().unwrap()) as usize;
        image[nt + 4..nt + 6].copy_from_slice(&object::pe::IMAGE_FILE_MACHINE_ARMNT.to_le_bytes());
        assert!(check_pe(&image, &[], &[]).unwrap_err().contains("x86"));
    }

    #[test]
    fn checks_library_and_symbol_independently() {
        // Use the project's own MinGW DLL as a PE fixture, without loading it.
        let exports = &["UURouteReady"];
        check_pe(TUN_ADAPTER, exports, &[("kernel32.dll", "GetLastError")]).unwrap();
        for pair in [
            ("other.dll", "GetLastError"),
            ("kernel32.dll", "getlasterror"),
        ] {
            assert!(
                check_pe(TUN_ADAPTER, exports, &[pair])
                    .unwrap_err()
                    .contains("缺少导入")
            );
        }
        assert!(
            check_pe(TUN_ADAPTER, &["MissingExport"], &[])
                .unwrap_err()
                .contains("MissingExport")
        );
    }

    #[test]
    fn fingerprint_excludes_only_build_metadata() {
        use object::{LittleEndian as LE, pe};
        // Add synthetic debug and certificate records to our own, never-loaded DLL.
        let mut bytes = TUN_ADAPTER.to_vec();
        let file = PeFile32::parse(&bytes[..]).unwrap();
        let nt = file.dos_header().nt_headers_offset() as usize;
        let section = file.section_table().iter().next().unwrap();
        let rva = section.virtual_address.get(LE);
        let raw = section.pointer_to_raw_data.get(LE) as usize;
        let directory = nt + 24 + 96;
        let cert = bytes.len();
        let mut word =
            |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        word(
            directory + 8 * pe::IMAGE_DIRECTORY_ENTRY_SECURITY,
            cert as u32,
        );
        word(directory + 8 * pe::IMAGE_DIRECTORY_ENTRY_SECURITY + 4, 16);
        word(directory + 8 * pe::IMAGE_DIRECTORY_ENTRY_DEBUG, rva);
        word(directory + 8 * pe::IMAGE_DIRECTORY_ENTRY_DEBUG + 4, 28);
        word(raw + 12, pe::IMAGE_DEBUG_TYPE_CODEVIEW);
        word(raw + 16, 24);
        word(raw + 20, rva + 28);
        word(raw + 24, (raw + 28) as u32);
        bytes[raw + 28..raw + 32].copy_from_slice(b"RSDS");
        bytes.extend_from_slice(&[16, 0, 0, 0, 0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let expected = route_fingerprint(&bytes).unwrap();
        for pos in [nt + 8, nt + 88, raw + 4, raw + 32, cert + 8] {
            bytes[pos] ^= 1;
        }
        assert_eq!(route_fingerprint(&bytes).unwrap(), expected);
        for pos in [nt + 16, raw + 48, raw + 96] {
            bytes[pos] ^= 1;
            assert_ne!(route_fingerprint(&bytes).as_ref(), Some(&expected));
            bytes[pos] ^= 1;
        }
        bytes.push(0);
        assert!(route_fingerprint(&bytes).is_none());
        assert!(route_fingerprint(&bytes[..cert]).is_none());
    }

    #[test]
    fn cold_only_build_cannot_be_promoted_by_matching_metadata() {
        let process = "95d7db7a8f607c1d49fbb7347378628fd36670f8fb2777fe5f31c09e65f4bec6";
        assert_eq!(
            verified_sample(Engine::LocalProxy, process),
            Some((5263, false))
        );
        assert_eq!(verified_sample(Engine::Tun2Proxy, process), None);
        assert_eq!(verified_sample(Engine::Tun2Proxy, &"0".repeat(64)), None);
    }
}
