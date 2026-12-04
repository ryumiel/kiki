use super::{
    resolver::{Records, Route, ServiceRecords, Target},
    RioHost, SERVICE_TYPE,
};
use std::{
    cell::UnsafeCell,
    ffi::{c_char, c_int, c_void, CStr, CString},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr,
    rc::Rc,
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
type RecordCallback = unsafe extern "C" fn(
    ServiceRef,
    u32,
    u32,
    i32,
    *const c_char,
    u16,
    u16,
    u16,
    *const u8,
    u32,
    *mut c_void,
);

const ADD: u32 = 2;
const SHARE_CONNECTION: u32 = 0x4000;
const RETURN_INTERMEDIATES: u32 = 0x1000;
const POLICY_DENIED: i32 = -65570;
const MAX_SERVICES: usize = 32;
const A: u16 = 1;
const AAAA: u16 = 28;
const SRV: u16 = 33;
const TXT: u16 = 16;
const IN: u16 = 1;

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
    fn DNSServiceConstructFullName(
        full_name: *mut c_char,
        name: *const c_char,
        kind: *const c_char,
        domain: *const c_char,
    ) -> i32;
    fn DNSServiceQueryRecord(
        service: *mut ServiceRef,
        flags: u32,
        interface: u32,
        name: *const c_char,
        record_type: u16,
        class: u16,
        callback: RecordCallback,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceRefSockFD(service: ServiceRef) -> c_int;
    fn DNSServiceProcessResult(service: ServiceRef) -> i32;
    fn DNSServiceRefDeallocate(service: ServiceRef);
    fn if_indextoname(index: u32, name: *mut c_char) -> *mut c_char;
    fn poll(fds: *mut PollFd, count: u32, timeout: c_int) -> c_int;
}

// Rc's raw pointer stays valid across moves of the strong owner. Keep that
// owner alive until all native operations using it have been deallocated.
fn state_ptr<T>(state: &Rc<UnsafeCell<T>>) -> *mut T {
    UnsafeCell::raw_get(Rc::as_ptr(state))
}

struct Operation(ServiceRef);

impl Operation {
    fn query(
        &self,
        interface: u32,
        name: &CStr,
        kind: u16,
        callback: RecordCallback,
        context: *mut c_void,
    ) -> Option<Self> {
        let mut op = self.0;
        // SAFETY: The shared ref is live and the query name is NUL-terminated.
        // The caller retains the matching callback context until deallocation.
        let status = unsafe {
            DNSServiceQueryRecord(
                &mut op,
                SHARE_CONNECTION | RETURN_INTERMEDIATES,
                interface,
                name.as_ptr(),
                kind,
                IN,
                callback,
                context,
            )
        };
        (status == 0).then(|| Self(op))
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        // SAFETY: Each Operation owns one live reference, dropped once on
        // this worker, with all child references dropped before the parent.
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

// SAFETY: The context is the worker's pinned-in-place BrowseEvents, live
// until the browse ref is released. Bonjour owns result strings during the call.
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
    } else if !name.is_null() && !kind.is_null() && !domain.is_null() {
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

struct ServiceState {
    interface: u32,
    full_name: CString,
    records: ServiceRecords,
}

fn srv_target(data: &[u8]) -> Option<Target> {
    let [_, _, _, _, port_hi, port_lo, labels @ ..] = data else {
        return None;
    };
    let mut labels = labels;
    let mut name = String::new();
    while let Some((&length, rest)) = labels.split_first() {
        if length == 0 {
            if !rest.is_empty() {
                return None;
            }
            return Target::new(&name, u16::from_be_bytes([*port_hi, *port_lo]));
        }
        if length > 63 {
            return None;
        }
        let (label, next) = rest.split_at_checked(usize::from(length))?;
        // The target is a hostname, so label escaping is unnecessary.
        if !label
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return None;
        }
        name.push_str(std::str::from_utf8(label).ok()?);
        name.push('.');
        labels = next;
    }
    None
}

// SAFETY: The SRV and TXT refs share a worker-owned, heap-stable context.
// The callbacks run serially and copy the supplied Bonjour RDATA in this call.
unsafe extern "C" fn on_record(
    _: ServiceRef,
    flags: u32,
    interface: u32,
    error: i32,
    owner: *const c_char,
    kind: u16,
    class: u16,
    len: u16,
    data: *const u8,
    ttl: u32,
    context: *mut c_void,
) {
    let service = &mut *context.cast::<ServiceState>();
    if error != 0 {
        service.records = ServiceRecords::default();
        return;
    }
    if interface != service.interface {
        return;
    }
    if class != IN
        || owner.is_null()
        || (data.is_null() && len != 0)
        || !CStr::from_ptr(owner)
            .to_bytes()
            .eq_ignore_ascii_case(service.full_name.as_bytes())
    {
        return;
    }
    let data = if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(data, usize::from(len))
    };
    let ttl = if flags & ADD == 0 { 0 } else { ttl };
    let now = Instant::now();
    match kind {
        SRV => service.records.targets.update(srv_target(data), ttl, now),
        TXT => service.records.properties.update(data.to_vec(), ttl, now),
        _ => {}
    }
}

struct AddressState {
    interface: u32,
    hostname: CString,
    records: Records<IpAddr>,
}

// SAFETY: This query owns a heap-stable context until deallocation. On
// success Bonjour supplies a NUL-terminated owner and len live RDATA bytes.
unsafe extern "C" fn on_address(
    _: ServiceRef,
    flags: u32,
    interface: u32,
    error: i32,
    owner: *const c_char,
    kind: u16,
    class: u16,
    len: u16,
    data: *const u8,
    ttl: u32,
    context: *mut c_void,
) {
    let addresses = &mut *context.cast::<AddressState>();
    if error != 0 {
        addresses.records = Records::default();
        return;
    }
    if interface != addresses.interface {
        return;
    }
    if class != IN
        || owner.is_null()
        || data.is_null()
        || !CStr::from_ptr(owner)
            .to_bytes()
            .eq_ignore_ascii_case(addresses.hostname.as_bytes())
    {
        return;
    }
    let bytes = std::slice::from_raw_parts(data, usize::from(len));
    let ip = match kind {
        A => <[u8; 4]>::try_from(bytes)
            .ok()
            .map(|ip| Ipv4Addr::from(ip).into()),
        AAAA => <[u8; 16]>::try_from(bytes)
            .ok()
            .map(|ip| Ipv6Addr::from(ip).into()),
        _ => None,
    };
    if let Some(ip) = ip {
        addresses
            .records
            .update(ip, if flags & ADD == 0 { 0 } else { ttl }, Instant::now());
    }
}

struct AddressLookup {
    // The native callback is dropped before its context.
    _operation: Operation,
    state: Rc<UnsafeCell<AddressState>>,
}

impl AddressLookup {
    fn start(connection: &Operation, interface: u32, hostname: CString, kind: u16) -> Option<Self> {
        let state = Rc::new(UnsafeCell::new(AddressState {
            interface,
            hostname: hostname.clone(),
            records: Records::default(),
        }));
        let operation = connection.query(
            interface,
            &hostname,
            kind,
            on_address,
            state_ptr(&state).cast(),
        )?;
        Some(Self {
            _operation: operation,
            state,
        })
    }
}

struct AddressQuery {
    a: AddressLookup,
    aaaa: AddressLookup,
    route: Route,
}

impl AddressQuery {
    fn start(connection: &Operation, interface: u32, route: Route) -> Option<Self> {
        let host = CString::new(format!("{}.", route.target.name)).ok()?;
        Some(Self {
            a: AddressLookup::start(connection, interface, host.clone(), A)?,
            aaaa: AddressLookup::start(connection, interface, host, AAAA)?,
            route,
        })
    }
}

fn interface_name(index: u32) -> Option<[c_char; 16]> {
    // IF_NAMESIZE on Darwin.
    let mut name = [0; 16];
    // SAFETY: Darwin's if_indextoname writes at most IF_NAMESIZE bytes.
    let found = unsafe { if_indextoname(index, name.as_mut_ptr()) };
    (!found.is_null()).then_some(name)
}

struct Service {
    // Child references must be deallocated before dropping callback state.
    _srv: Operation,
    _txt: Operation,
    addresses: Option<AddressQuery>,
    state: Rc<UnsafeCell<ServiceState>>,
    instance: Instance,
    interface_name: [c_char; 16],
}

impl Service {
    fn start(connection: &Operation, instance: Instance) -> Option<Self> {
        let interface_name = interface_name(instance.interface)?;
        // kDNSServiceMaxDomainName includes the trailing NUL.
        let mut full_name = [0; 1009];
        // SAFETY: All inputs are live C strings and the output buffer has
        // kDNSServiceMaxDomainName bytes as required by Bonjour.
        let status = unsafe {
            DNSServiceConstructFullName(
                full_name.as_mut_ptr(),
                instance.name.as_ptr(),
                instance.kind.as_ptr(),
                instance.domain.as_ptr(),
            )
        };
        if status != 0 {
            return None;
        }
        // SAFETY: The successful construction initialized a NUL-terminated name
        // within the output buffer.
        let full_name = unsafe { CStr::from_ptr(full_name.as_ptr()) }.to_owned();
        let state = Rc::new(UnsafeCell::new(ServiceState {
            interface: instance.interface,
            full_name: full_name.clone(),
            records: ServiceRecords::default(),
        }));
        let context = state_ptr(&state).cast();
        let srv = connection.query(instance.interface, &full_name, SRV, on_record, context)?;
        let txt = connection.query(instance.interface, &full_name, TXT, on_record, context)?;
        Some(Self {
            _srv: srv,
            _txt: txt,
            addresses: None,
            state,
            instance,
            interface_name,
        })
    }

    fn refresh(&mut self, connection: &Operation, now: Instant) {
        // SAFETY: The worker dispatches callbacks only in ProcessResult.
        // This borrow is used to copy the route before any further native call.
        let route = unsafe { &*state_ptr(&self.state) }.records.route(now);
        if self.addresses.as_ref().map(|active| &active.route) == route.as_ref() {
            return;
        }
        self.addresses =
            route.and_then(|route| AddressQuery::start(connection, self.instance.interface, route));
    }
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
    // SAFETY: Bonjour initializes this writable reference slot on success.
    let status = unsafe { DNSServiceCreateConnection(&mut connection) };
    if status != 0 {
        return Err(discovery_error(status));
    }
    let connection = Operation(connection);
    let events = UnsafeCell::new(BrowseEvents::default());
    let kind = CString::new(SERVICE_TYPE).unwrap();
    let domain = c"local.";
    let mut browse = connection.0;
    // SAFETY: The shared ref and input strings are live. The events context
    // stays in place until after the browse reference has been released.
    let status = unsafe {
        DNSServiceBrowse(
            &mut browse,
            SHARE_CONNECTION,
            0,
            kind.as_ptr(),
            domain.as_ptr(),
            on_browse,
            events.get().cast(),
        )
    };
    if status != 0 {
        return Err(discovery_error(status));
    }
    let _browse = Operation(browse);
    let mut services: Vec<Service> = Vec::new();
    let mut fd = PollFd {
        // SAFETY: The operation owns an initialized connection reference.
        fd: unsafe { DNSServiceRefSockFD(connection.0) },
        events: 1,
        revents: 0,
    };
    if fd.fd < 0 {
        return Err(discovery_error(-1));
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        // SAFETY: The pointer describes exactly one initialized pollfd.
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
        // SAFETY: The connection and its registered contexts are live. Only
        // this worker dispatches callbacks, after poll reported readable data.
        let status = unsafe { DNSServiceProcessResult(connection.0) };
        // SAFETY: ProcessResult has returned, and the mutable borrow ends
        // before any other Bonjour calls. Callbacks also access this cell.
        let (error, instances) = unsafe {
            let events = &mut *events.get();
            (events.error, std::mem::take(&mut events.instances))
        };
        if status != 0 || error != 0 {
            return Err(discovery_error(if error != 0 { error } else { status }));
        }
        for (added, instance) in instances {
            if !added {
                services.retain(|service| service.instance != instance);
            } else if services.len() < MAX_SERVICES
                && !services.iter().any(|s| s.instance == instance)
            {
                services.extend(Service::start(&connection, instance));
            }
        }
        let now = Instant::now();
        for service in &mut services {
            service.refresh(&connection, now);
        }
    }
    let now = Instant::now();
    Ok(services
        .into_iter()
        .filter_map(|service| {
            let addresses = service.addresses.as_ref()?;
            if interface_name(service.instance.interface)? != service.interface_name {
                return None;
            }
            // SAFETY: No more callbacks are dispatched during result
            // collection. The operations keep all three contexts live.
            let address = unsafe {
                let service_state = &*state_ptr(&service.state);
                let a = &*state_ptr(&addresses.a.state);
                let aaaa = &*state_ptr(&addresses.aaaa.state);
                service_state.records.endpoint(
                    &addresses.route,
                    [&a.records, &aaaa.records],
                    service.instance.interface,
                    now,
                )?
            };
            Some(RioHost {
                name: service.instance.name.to_string_lossy().into_owned(),
                address: address.to_string(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_userdata_survives_moving_its_strong_owner() {
        let state = Rc::new(UnsafeCell::new(1));
        let userdata = state_ptr(&state);
        let stored = [state];

        // SAFETY: stored still owns the allocation, and no reference to its
        // contents overlaps the simulated callback's raw access.
        unsafe {
            *userdata = 2;
            assert_eq!(*state_ptr(&stored[0]), 2);
        }
    }

    #[test]
    fn srv_requires_a_complete_local_hostname() {
        assert_eq!(
            srv_target(b"\0\0\0\0\xba\x87\x03Rio\x05local\0"),
            Target::new("rio.local.", 47751),
        );
        for invalid in [
            b"\0\0\0\0\xba\x87\x03Rio\x05local".as_slice(),
            b"\0\0\0\0\xba\x87\x03Rio\x05local\0X",
            b"\0\0\0\0\xba\x87\xc0\x0c",
            b"\0\0\0\0\xba\x87\x03Rio\x03com\0",
        ] {
            assert_eq!(srv_target(invalid), None);
        }
    }
}
