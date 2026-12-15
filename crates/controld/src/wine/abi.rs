//! Read-only checks on the exact bytes staged for Wine. Metadata alone never
//! authorizes calling a C++ entry point.
use object::{Architecture, Object, ObjectKind, read::pe::PeFile32};
use serde::Serialize;
use uu_linux_hybrid::acceleration::Engine;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Compatibility {
    pub build: i32,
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
    let (build, start_verified) = verified_sample(engine, &hash).ok_or_else(|| {
        format!(
            "{} 的 PE 接口匹配，但 SHA-256 不属于已验证构建，已停止加载。",
            engine.dll()
        )
    })?;
    Ok(Compatibility {
        build,
        start_verified,
        required_imports: imports.len(),
        required_exports: exports.len(),
    })
}

pub(crate) fn engine_build(engine: Engine, hash: &str) -> Option<i32> {
    verified_sample(engine, hash).map(|(build, _)| build)
}

// Keep the startup decision adjacent to the exact binary it was tested on.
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
