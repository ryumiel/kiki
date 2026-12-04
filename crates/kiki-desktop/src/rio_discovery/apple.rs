use super::{resolver::AddressHint, RioHost, SERVICE_TYPE};
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    ptr,
    time::{Duration, Instant},
};

type ServiceRef = *mut c_void;
type BrowseCallback = unsafe extern "C" fn(
    ServiceRef,
    u32,
    u32,
    i32,
    *const c_char,
    *const c_char,
    *const c_char,
    *mut c_void,
);
type ResolveCallback = unsafe extern "C" fn(
    ServiceRef,
    u32,
    u32,
    i32,
    *const c_char,
    *const c_char,
    u16,
    u16,
    *const u8,
    *mut c_void,
);
type AddressCallback =
    unsafe extern "C" fn(ServiceRef, u32, u32, i32, *const c_char, *const u8, u32, *mut c_void);

const ADD: u32 = 2;
const SHARE_CONNECTION: u32 = 0x4000;
const POLICY_DENIED: i32 = -65570;
const MAX_SERVICES: usize = 32;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[link(name = "System")]
extern "C" {
    fn DNSServiceCreateConnection(service: *mut ServiceRef) -> i32;
    fn DNSServiceBrowse(
        service: *mut ServiceRef,
        flags: u32,
        interface: u32,
        kind: *const c_char,
        domain: *const c_char,
        callback: BrowseCallback,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceResolve(
        service: *mut ServiceRef,
        flags: u32,
        interface: u32,
        name: *const c_char,
        kind: *const c_char,
        domain: *const c_char,
        callback: ResolveCallback,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceGetAddrInfo(
        service: *mut ServiceRef,
        flags: u32,
        interface: u32,
        protocols: u32,
        host: *const c_char,
        callback: AddressCallback,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceRefSockFD(service: ServiceRef) -> c_int;
    fn DNSServiceProcessResult(service: ServiceRef) -> i32;
    fn DNSServiceRefDeallocate(service: ServiceRef);
    fn poll(fds: *mut PollFd, count: u32, timeout: c_int) -> c_int;
}

struct Operation(ServiceRef);

impl Drop for Operation {
    fn drop(&mut self) {
        unsafe { DNSServiceRefDeallocate(self.0) }
    }
}

#[derive(Eq, PartialEq)]
struct Instance {
    name: CString,
    kind: CString,
    domain: CString,
    interface: u32,
}

#[derive(Default)]
struct BrowseEvents {
    error: i32,
    instances: Vec<(bool, Instance)>,
}

unsafe extern "C" fn on_browse(
    _: ServiceRef,
    flags: u32,
    interface: u32,
    error: i32,
    name: *const c_char,
    kind: *const c_char,
    domain: *const c_char,
    context: *mut c_void,
) {
    let events = &mut *context.cast::<BrowseEvents>();
    if error != 0 {
        events.error = error;
    } else {
        events.instances.push((
            flags & ADD != 0,
            Instance {
                name: CStr::from_ptr(name).to_owned(),
                kind: CStr::from_ptr(kind).to_owned(),
                domain: CStr::from_ptr(domain).to_owned(),
                interface,
            },
        ));
    }
}

#[derive(Default)]
struct Resolution {
    target: Option<(CString, u16)>,
    interface: u32,
    hint: AddressHint,
    addresses: Vec<(SocketAddr, Instant)>,
}

unsafe extern "C" fn on_resolve(
    _: ServiceRef,
    _: u32,
    interface: u32,
    error: i32,
    _: *const c_char,
    host: *const c_char,
    port: u16,
    txt_len: u16,
    txt: *const u8,
    context: *mut c_void,
) {
    let resolution = &mut *context.cast::<Resolution>();
    if error != 0 || port == 0 || interface != resolution.interface || host.is_null() {
        return;
    }
    let host = CStr::from_ptr(host);
    if !host.to_bytes().to_ascii_lowercase().ends_with(b".local.") {
        return;
    }
    resolution.hint = if txt_len == 0 {
        AddressHint::Absent
    } else if txt.is_null() {
        AddressHint::Invalid
    } else {
        AddressHint::from_txt(std::slice::from_raw_parts(txt, usize::from(txt_len)))
    };
    resolution.target = Some((host.to_owned(), u16::from_be(port)));
}

// Darwin sockaddr structs start with length and family bytes. Copy address
// bytes before returning to the system. The interface belongs to this peer.
unsafe extern "C" fn on_address(
    _: ServiceRef,
    flags: u32,
    interface: u32,
    error: i32,
    _: *const c_char,
    addr: *const u8,
    ttl: u32,
    context: *mut c_void,
) {
    if error != 0 || addr.is_null() {
        return;
    }
    let resolution = &mut *context.cast::<Resolution>();
    if interface != resolution.interface {
        return;
    }
    let Some((_, port)) = resolution.target.as_ref() else {
        return;
    };
    let addr = std::slice::from_raw_parts(addr, usize::from(*addr));
    let address = match addr {
        [16, 2, ..] => {
            let ip = Ipv4Addr::new(addr[4], addr[5], addr[6], addr[7]);
            SocketAddr::from((ip, *port))
        }
        [28, 30, ..] => {
            let ip = Ipv6Addr::from(<[u8; 16]>::try_from(&addr[8..24]).unwrap());
            let scope = if ip.is_unicast_link_local() {
                interface
            } else {
                0
            };
            SocketAddr::V6(SocketAddrV6::new(ip, *port, 0, scope))
        }
        _ => return,
    };
    resolution.addresses.retain(|(entry, _)| *entry != address);
    if flags & ADD != 0 && ttl != 0 {
        resolution
            .addresses
            .push((address, Instant::now() + Duration::from_secs(ttl.into())));
    }
}

struct Service {
    // Child references must be deallocated before dropping the callback state.
    lookup: Option<Operation>,
    resolve: Option<Operation>,
    resolution: Box<Resolution>,
    instance: Instance,
}

fn discovery_error(status: i32) -> String {
    if status == POLICY_DENIED {
        "Allow Kiki in Local Network settings to find or connect to a Rio Host.".into()
    } else {
        "Rio discovery is unavailable. Enter the host address manually.".into()
    }
}

pub(super) fn browse() -> Result<Vec<RioHost>, String> {
    // The DNS-SD connection and its callback contexts are used only on this
    // worker, and all children are dropped before their parent connection.
    let mut connection = ptr::null_mut();
    let status = unsafe { DNSServiceCreateConnection(&mut connection) };
    if status != 0 {
        return Err(discovery_error(status));
    }
    let connection = Operation(connection);
    let mut events = BrowseEvents::default();
    let kind = CString::new(SERVICE_TYPE).unwrap();
    let domain = c"local.";
    let mut browse = connection.0;
    let status = unsafe {
        DNSServiceBrowse(
            &mut browse,
            SHARE_CONNECTION,
            0,
            kind.as_ptr(),
            domain.as_ptr(),
            on_browse,
            ptr::from_mut(&mut events).cast(),
        )
    };
    if status != 0 {
        return Err(discovery_error(status));
    }
    let _browse = Operation(browse);
    let mut services: Vec<Service> = Vec::new();
    let mut fd = PollFd {
        fd: unsafe { DNSServiceRefSockFD(connection.0) },
        events: 1,
        revents: 0,
    };
    if fd.fd < 0 {
        return Err(discovery_error(-1));
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let ready = unsafe { poll(&mut fd, 1, remaining.as_millis().max(1) as i32) };
        if ready < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if ready < 0 || (ready > 0 && fd.revents & 1 == 0) {
            return Err(discovery_error(-1));
        }
        if ready == 0 {
            break;
        }
        let status = unsafe { DNSServiceProcessResult(connection.0) };
        if status != 0 || events.error != 0 {
            return Err(discovery_error(if events.error != 0 {
                events.error
            } else {
                status
            }));
        }
        for (added, instance) in events.instances.drain(..) {
            if !added {
                services.retain(|service| service.instance != instance);
            } else if services.len() < MAX_SERVICES
                && !services.iter().any(|s| s.instance == instance)
            {
                let mut resolution = Box::new(Resolution {
                    interface: instance.interface,
                    ..Resolution::default()
                });
                let mut op = connection.0;
                let status = unsafe {
                    DNSServiceResolve(
                        &mut op,
                        SHARE_CONNECTION,
                        instance.interface,
                        instance.name.as_ptr(),
                        instance.kind.as_ptr(),
                        instance.domain.as_ptr(),
                        on_resolve,
                        ptr::from_mut(resolution.as_mut()).cast(),
                    )
                };
                if status == 0 {
                    services.push(Service {
                        lookup: None,
                        resolve: Some(Operation(op)),
                        resolution,
                        instance,
                    });
                }
            }
        }
        for service in &mut services {
            if let (Some((target, _)), Some(resolve)) = (
                service.resolution.target.as_ref(),
                service
                    .resolve
                    .take_if(|_| service.resolution.target.is_some()),
            ) {
                drop(resolve);
                let mut op = connection.0;
                let status = unsafe {
                    DNSServiceGetAddrInfo(
                        &mut op,
                        SHARE_CONNECTION,
                        service.instance.interface,
                        3, // Query both A and AAAA, including on a dual-stack interface.
                        target.as_ptr(),
                        on_address,
                        ptr::from_mut(service.resolution.as_mut()).cast(),
                    )
                };
                if status == 0 {
                    service.lookup = Some(Operation(op));
                }
            }
        }
    }
    let now = Instant::now();
    Ok(services
        .into_iter()
        .filter_map(|service| {
            let resolved = service.resolution;
            let address = resolved.hint.select(
                resolved
                    .addresses
                    .into_iter()
                    .filter_map(|(addr, expires)| (now < expires).then_some(addr)),
            )?;
            Some(RioHost {
                name: service.instance.name.to_string_lossy().into_owned(),
                address: address.to_string(),
            })
        })
        .collect())
}
