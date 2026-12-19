use std::ptr::{addr_of, null, null_mut};
use windows_sys::core::w;
use windows_sys::Win32::{
    NetworkManagement::IpHelper::{
        ConvertInterfaceLuidToAlias, FreeMibTable, GetIpInterfaceTable, MIB_IPINTERFACE_ROW,
    },
    Networking::WinSock::AF_INET,
    System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    },
};

pub(super) fn shared_access_running() -> Option<bool> {
    // SAFETY: local, query-only handles. Close each handle after its last use.
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return None;
        }
        let service = OpenServiceW(manager, w!("SharedAccess"), SERVICE_QUERY_STATUS);
        CloseServiceHandle(manager);
        if service.is_null() {
            return None;
        }
        let mut status = SERVICE_STATUS::default();
        let ok = QueryServiceStatus(service, &mut status);
        CloseServiceHandle(service);
        (ok != 0).then_some(status.dwCurrentState == SERVICE_RUNNING)
    }
}

pub(super) fn forwarding_interfaces_with_index() -> Option<Vec<(u32, String)>> {
    // SAFETY: IP Helper allocates a variable-length table with NumEntries rows.
    // Copy all names before freeing the table. No pointers escape this block.
    unsafe {
        let mut table = null_mut();
        if GetIpInterfaceTable(AF_INET, &mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            addr_of!((*table).Table).cast::<MIB_IPINTERFACE_ROW>(),
            (*table).NumEntries as usize,
        );
        let items = rows
            .iter()
            .filter(|row| row.ForwardingEnabled)
            .map(|row| {
                let mut buf = [0u16; 257]; // IF_MAX_STRING_SIZE + NUL
                let name = if ConvertInterfaceLuidToAlias(
                    &row.InterfaceLuid,
                    buf.as_mut_ptr(),
                    buf.len(),
                ) != 0
                {
                    format!("网卡 #{}", row.InterfaceIndex)
                } else {
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    String::from_utf16_lossy(&buf[..len])
                };
                (row.InterfaceIndex, name)
            })
            .collect();
        FreeMibTable(table.cast());
        Some(items)
    }
}

pub(super) fn forwarding_interfaces() -> Option<Vec<String>> {
    forwarding_interfaces_with_index()
        .map(|items| items.into_iter().map(|(_, name)| name).collect())
}

pub(super) fn route() -> Option<String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetIpForwardTable2, MIB_IPFORWARD_ROW2};
    // SAFETY: table rows and interface LUIDs are borrowed only until FreeMibTable.
    unsafe {
        let mut table = null_mut();
        if GetIpForwardTable2(AF_INET, &mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table).NumEntries as usize,
        );
        let mut routes = Vec::new();
        for row in rows
            .iter()
            .filter(|r| r.DestinationPrefix.PrefixLength == 0)
        {
            let mut buf = [0u16; 257];
            if ConvertInterfaceLuidToAlias(&row.InterfaceLuid, buf.as_mut_ptr(), buf.len()) != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(
                &buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())],
            );
            if name.eq_ignore_ascii_case("kaze-tun") {
                continue;
            }
            let gateway =
                std::net::Ipv4Addr::from(row.NextHop.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes());
            routes.push(format!("{name} ({gateway})"));
        }
        FreeMibTable(table.cast());
        routes.sort();
        (!routes.is_empty()).then(|| routes.join(", "))
    }
}
