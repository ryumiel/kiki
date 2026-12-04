use super::{resolver::AddressHint, RioHost, SERVICE_TYPE};
use std::{
    collections::HashMap,
    ffi::c_void,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    ptr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{GUID, PCWSTR, PWSTR},
    Win32::NetworkManagement::{
        Dns::{
            DnsFree, DnsFreeRecordList, DnsServiceBrowse, DnsServiceBrowseCancel,
            DnsServiceFreeInstance, DnsServiceResolve, DnsServiceResolveCancel, DNS_RECORDW,
            DNS_SERVICE_BROWSE_REQUEST, DNS_SERVICE_BROWSE_REQUEST_0, DNS_SERVICE_CANCEL,
            DNS_SERVICE_INSTANCE, DNS_SERVICE_RESOLVE_REQUEST, DNS_TYPE_PTR,
        },
        IpHelper::{
            FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_ROW2, MIB_IF_TABLE2,
        },
        Ndis::IfOperStatusUp,
    },
};

const REQUEST_PENDING: i32 = 9506;
const MAX_SERVICES: usize = 32;
const UNAVAILABLE: &str = "Rio discovery is unavailable. Enter the host address manually.";

enum Event {
    Browse(String, u32),
    Resolved(String, Resolution),
    BrowseFailed,
}

type CallbackSender = mpsc::Sender<(usize, Event)>;

static NEXT_REQUEST: AtomicUsize = AtomicUsize::new(1);
// Late callbacks from canceled queries only carry an integer cookie. They can
// free system results safely after the receiving scan has already ended.
static CALLBACKS: LazyLock<Mutex<HashMap<usize, CallbackSender>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct Request {
    token: usize,
    cancel: DNS_SERVICE_CANCEL,
    resolving: bool,
    pending: bool,
}

impl Request {
    fn new(sender: &CallbackSender, resolving: bool) -> Self {
        let token = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        CALLBACKS.lock().unwrap().insert(token, sender.clone());
        Self {
            token,
            cancel: DNS_SERVICE_CANCEL::default(),
            resolving,
            pending: false,
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        CALLBACKS.lock().unwrap().remove(&self.token);
        if self.pending {
            unsafe {
                if self.resolving {
                    DnsServiceResolveCancel(&self.cancel);
                } else {
                    DnsServiceBrowseCancel(&self.cancel);
                }
            }
        }
    }
}

fn publish(token: usize, event: Event) {
    if let Some(sender) = CALLBACKS.lock().unwrap().get(&token) {
        let _ = sender.send((token, event));
    }
}

unsafe extern "system" fn on_browse(
    status: u32,
    context: *const c_void,
    records: *const DNS_RECORDW,
) {
    if status == 0 {
        let mut next = records;
        while let Some(record) = next.as_ref() {
            if record.wType == DNS_TYPE_PTR.0 {
                let target = record.Data.PTR.pNameHost;
                if !target.is_null() {
                    if let Ok(name) = target.to_string() {
                        publish(context as usize, Event::Browse(name, record.dwTtl));
                    }
                }
            }
            next = record.pNext;
        }
    } else {
        publish(context as usize, Event::BrowseFailed);
    }
    if !records.is_null() {
        DnsFree(Some(records.cast()), DnsFreeRecordList);
    }
}

struct Resolution {
    interface: u32,
    port: u16,
    hint: AddressHint,
    addresses: Vec<IpAddr>,
}

unsafe fn address_hint(instance: &DNS_SERVICE_INSTANCE) -> AddressHint {
    let count = instance.dwPropertyCount as usize;
    if count == 0 {
        return AddressHint::Absent;
    }
    if instance.keys.is_null() || instance.values.is_null() || count > 512 {
        return AddressHint::Invalid;
    }

    let keys = std::slice::from_raw_parts(instance.keys, count);
    let values = std::slice::from_raw_parts(instance.values, count);
    let mut hint = AddressHint::Absent;
    for (key, value) in keys.iter().zip(values) {
        if key.is_null() {
            return AddressHint::Invalid;
        }
        let Ok(key) = key.to_string() else {
            return AddressHint::Invalid;
        };
        let value = (!value.is_null()).then(|| value.to_string().ok()).flatten();
        hint.record(key.as_bytes(), value.as_deref().map(str::as_bytes));
    }
    hint
}

unsafe extern "system" fn on_resolve(
    status: u32,
    context: *const c_void,
    instance: *const DNS_SERVICE_INSTANCE,
) {
    if let Some(result) = instance.as_ref() {
        if status == 0
            && result.wPort != 0
            && !result.pszInstanceName.is_null()
            && !result.pszHostName.is_null()
        {
            if let (Ok(name), Ok(target)) = (
                result.pszInstanceName.to_string(),
                result.pszHostName.to_string(),
            ) {
                if target
                    .trim_end_matches('.')
                    .to_ascii_lowercase()
                    .ends_with(".local")
                {
                    let mut addresses = Vec::new();
                    if let Some(ip) = result.ip4Address.as_ref() {
                        addresses.push(Ipv4Addr::from(ip.to_ne_bytes()).into());
                    }
                    if let Some(ip) = result.ip6Address.as_ref() {
                        addresses.push(Ipv6Addr::from(ip.IP6Byte).into());
                    }
                    publish(
                        context as usize,
                        Event::Resolved(
                            name,
                            Resolution {
                                interface: result.dwInterfaceIndex,
                                port: result.wPort,
                                hint: address_hint(result),
                                addresses,
                            },
                        ),
                    );
                }
            }
        }
        DnsServiceFreeInstance(instance);
    }
}

fn interfaces() -> Result<HashMap<u32, GUID>, String> {
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) }.0 != 0 || table.is_null() {
        return Err(UNAVAILABLE.into());
    }
    let result = unsafe {
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        let result = rows
            .iter()
            .filter(|row| row.OperStatus == IfOperStatusUp && row.Type != IF_TYPE_SOFTWARE_LOOPBACK)
            .map(|row| (row.InterfaceIndex, row.InterfaceGuid))
            .collect();
        FreeMibTable(table.cast());
        result
    };
    Ok(result)
}

struct Service {
    request: Request,
    _query: Vec<u16>,
    name: String,
    expires: Instant,
    address: Option<SocketAddr>,
}

pub(super) fn browse() -> Result<Vec<RioHost>, String> {
    let suffix = format!(".{SERVICE_TYPE}.local");
    let query: Vec<_> = format!("{SERVICE_TYPE}.local.\0").encode_utf16().collect();
    let (sender, receiver) = mpsc::channel();
    let initial_interfaces = interfaces()?;
    let mut browsers = HashMap::new();
    for &interface in initial_interfaces.keys() {
        let mut browse = Request::new(&sender, false);
        let params = DNS_SERVICE_BROWSE_REQUEST {
            Version: 1,
            InterfaceIndex: interface,
            QueryName: PCWSTR(query.as_ptr()),
            Anonymous: DNS_SERVICE_BROWSE_REQUEST_0 {
                pBrowseCallback: Some(on_browse),
            },
            pQueryContext: browse.token as *mut c_void,
        };
        browse.pending =
            unsafe { DnsServiceBrowse(&params, &mut browse.cancel) } == REQUEST_PENDING;
        if browse.pending {
            browsers.insert(browse.token, (interface, browse));
        }
    }
    if browsers.is_empty() && !initial_interfaces.is_empty() {
        return Err(UNAVAILABLE.into());
    }
    let mut services: HashMap<(u32, String), Service> = HashMap::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !browsers.is_empty() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match receiver.recv_timeout(remaining) {
            Ok((token, Event::Browse(name, ttl))) => {
                let Some(&(interface, _)) = browsers.get(&token) else {
                    continue;
                };
                let name_without_root = name.trim_end_matches('.');
                let key = name_without_root.to_ascii_lowercase();
                let Some(label) = key.strip_suffix(&suffix) else {
                    continue;
                };
                let expires = Instant::now() + Duration::from_secs(ttl.into());
                let display_name = name_without_root[..label.len()].to_owned();
                let service_key = (interface, key);
                if ttl == 0 {
                    services.remove(&service_key);
                } else if let Some(service) = services.get_mut(&service_key) {
                    service.expires = expires;
                } else if !display_name.is_empty() && services.len() < MAX_SERVICES {
                    let mut query: Vec<_> = name.encode_utf16().chain([0]).collect();
                    let mut request = Request::new(&sender, true);
                    let params = DNS_SERVICE_RESOLVE_REQUEST {
                        Version: 1,
                        InterfaceIndex: interface,
                        QueryName: PWSTR(query.as_mut_ptr()),
                        pResolveCompletionCallback: Some(on_resolve),
                        pQueryContext: request.token as *mut c_void,
                    };
                    request.pending = unsafe { DnsServiceResolve(&params, &mut request.cancel) }
                        == REQUEST_PENDING;
                    if request.pending {
                        services.insert(
                            service_key,
                            Service {
                                request,
                                _query: query,
                                name: display_name,
                                expires,
                                address: None,
                            },
                        );
                    }
                }
            }
            Ok((token, Event::Resolved(name, resolution))) => {
                for ((interface, key), service) in &mut services {
                    if service.request.token != token
                        || !name.trim_end_matches('.').eq_ignore_ascii_case(key)
                        || (resolution.interface != 0 && resolution.interface != *interface)
                    {
                        continue;
                    }

                    service.address =
                        resolution
                            .hint
                            .select(resolution.addresses.iter().map(|&ip| match ip {
                                IpAddr::V6(ip) if ip.is_unicast_link_local() => SocketAddr::V6(
                                    SocketAddrV6::new(ip, resolution.port, 0, *interface),
                                ),
                                ip => SocketAddr::new(ip, resolution.port),
                            }));
                    break;
                }
            }
            Ok((token, Event::BrowseFailed)) => {
                if let Some((interface, _)) = browsers.remove(&token) {
                    services.retain(|(candidate, _), _| *candidate != interface);
                }
            }
            Err(_) => break,
        }
    }
    let current_interfaces = interfaces()?;
    let now = Instant::now();
    Ok(services
        .into_iter()
        .filter_map(|((interface, _), service)| {
            if now >= service.expires
                || current_interfaces.get(&interface) != initial_interfaces.get(&interface)
            {
                return None;
            }
            Some(RioHost {
                name: service.name,
                address: service.address?.to_string(),
            })
        })
        .collect())
}
