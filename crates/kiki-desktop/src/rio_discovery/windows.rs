use super::{
    resolver::{AddressRecords, Records, Route, ServiceRecords, Target},
    RioHost, SERVICE_TYPE,
};
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::{offset_of, size_of},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    ptr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{GUID, PCWSTR, PWSTR},
    Win32::Foundation::DNS_INFO_NO_RECORDS,
    Win32::NetworkManagement::{
        Dns::{
            DnsCharSetUnicode, DnsFree, DnsFreeRecordList, DnsRecordCopyEx, DnsServiceBrowse,
            DnsServiceBrowseCancel, DnsStartMulticastQuery, DnsStopMulticastQuery,
            DNS_QUERY_REQUEST_VERSION1, DNS_QUERY_RESULT, DNS_RECORDW, DNS_SERVICE_BROWSE_REQUEST,
            DNS_SERVICE_BROWSE_REQUEST_0, DNS_SERVICE_CANCEL, DNS_TXT_DATAW, DNS_TYPE_A,
            DNS_TYPE_AAAA, DNS_TYPE_PTR, DNS_TYPE_SRV, DNS_TYPE_TEXT, MDNS_QUERY_HANDLE,
            MDNS_QUERY_REQUEST,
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
    Records(Vec<Record>),
    RecordQueryFailed(i32),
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
    pending: bool,
}

impl Request {
    fn new(sender: &CallbackSender) -> Self {
        let token = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        CALLBACKS.lock().unwrap().insert(token, sender.clone());
        Self {
            token,
            cancel: DNS_SERVICE_CANCEL::default(),
            pending: false,
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        CALLBACKS.lock().unwrap().remove(&self.token);
        if self.pending {
            // SAFETY: This handle was initialized by a pending DnsServiceBrowse.
            unsafe {
                DnsServiceBrowseCancel(&self.cancel);
            }
        }
    }
}

fn publish(token: usize, event: Event) {
    if let Some(sender) = CALLBACKS.lock().unwrap().get(&token) {
        let _ = sender.send((token, event));
    }
}

// SAFETY: DNSAPI owns each returned PTR list until the callback frees it.
// Read only the common header and the union member selected by wType.
unsafe extern "system" fn on_browse(
    status: u32,
    context: *const c_void,
    records: *const DNS_RECORDW,
) {
    if status == 0 {
        let mut next = records;
        while !next.is_null() {
            if (*next).wType == DNS_TYPE_PTR.0 {
                let target = (*next).Data.PTR.pNameHost;
                if !target.is_null() {
                    if let Ok(name) = target.to_string() {
                        publish(context as usize, Event::Browse(name, (*next).dwTtl));
                    }
                }
            }
            next = (*next).pNext;
        }
    } else {
        publish(context as usize, Event::BrowseFailed);
    }
    if !records.is_null() {
        DnsFree(Some(records.cast()), DnsFreeRecordList);
    }
}

struct RecordQuery {
    token: usize,
    handle: Box<MDNS_QUERY_HANDLE>,
    _name: Box<[u16]>,
    _request: Box<MDNS_QUERY_REQUEST>,
}

impl RecordQuery {
    fn start(sender: &CallbackSender, interface: u32, name: &str, kind: u16) -> Option<Self> {
        let token = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        let name: Box<[u16]> = name.encode_utf16().chain([0]).collect();
        let request = Box::new(MDNS_QUERY_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1.0,
            Query: PCWSTR(name.as_ptr()),
            QueryType: kind,
            InterfaceIndex: interface,
            pQueryCallback: Some(on_records),
            pQueryContext: token as *mut c_void,
            ..Default::default()
        });
        let mut handle = Box::new(MDNS_QUERY_HANDLE::default());
        CALLBACKS.lock().unwrap().insert(token, sender.clone());
        // SAFETY: Request, UTF-16 name, and output handle stay at fixed
        // addresses until the matching stop; the context is an opaque cookie.
        if unsafe { DnsStartMulticastQuery(&*request, &mut *handle) } != 0 {
            CALLBACKS.lock().unwrap().remove(&token);
            return None;
        }
        Some(Self {
            token,
            handle,
            _name: name,
            _request: request,
        })
    }
}

impl Drop for RecordQuery {
    fn drop(&mut self) {
        CALLBACKS.lock().unwrap().remove(&self.token);
        // SAFETY: Pass the same live handle storage used for the successful
        // start. Removing the cookie first makes late callbacks inert.
        unsafe { DnsStopMulticastQuery(&mut *self.handle) };
    }
}

struct Record {
    owner: String,
    ttl: u32,
    data: RecordData,
}

enum RecordData {
    Target(Option<Target>),
    Text(Vec<u8>),
    Address(IpAddr),
}

// SAFETY: The caller holds the original, live DNSAPI TXT record.
// windnsdef.h defines the record extent from Data + wDataLength and the
// TXT pointer tail from the offset of pStringArray plus a pointer per string.
unsafe fn txt(record: *const DNS_RECORDW) -> Option<Vec<u8>> {
    let data = ptr::addr_of!((*record).Data).cast::<u8>();
    let data_len = usize::from((*record).wDataLength);
    let entries_offset = offset_of!(DNS_TXT_DATAW, pStringArray);
    if data_len < entries_offset {
        return None;
    }
    let count = data.cast::<u32>().read() as usize;
    if count > (data_len - entries_offset) / size_of::<PWSTR>() {
        return None;
    }
    let entries = std::slice::from_raw_parts(data.add(entries_offset).cast::<PWSTR>(), count);
    let mut text = Vec::new();
    for entry in entries {
        if entry.is_null() {
            return None;
        }
        let value = entry.to_string().ok()?;
        text.push(u8::try_from(value.len()).ok()?);
        text.extend(value.bytes());
    }
    Some(text)
}

// SAFETY: DNSAPI returned this live Unicode record. Its header and the
// type-selected data are readable. Avoid forming a reference to the whole
// variable-sized record, and copy names and data before the caller frees it.
unsafe fn read_record(record: *const DNS_RECORDW) -> Option<Record> {
    if (*record).pName.is_null() {
        return None;
    }
    let owner = (*record).pName.to_string().ok()?;
    let data = match (*record).wType {
        kind if kind == DNS_TYPE_SRV.0 => {
            let srv = (*record).Data.SRV;
            let target = (!srv.pNameTarget.is_null())
                .then(|| srv.pNameTarget.to_string().ok())
                .flatten()
                .and_then(|name| Target::new(&name, srv.wPort));
            RecordData::Target(target)
        }
        kind if kind == DNS_TYPE_TEXT.0 => {
            RecordData::Text(txt(record).unwrap_or_else(|| vec![255]))
        }
        kind if kind == DNS_TYPE_A.0 => {
            RecordData::Address(Ipv4Addr::from((*record).Data.A.IpAddress.to_ne_bytes()).into())
        }
        kind if kind == DNS_TYPE_AAAA.0 => {
            RecordData::Address(Ipv6Addr::from((*record).Data.AAAA.Ip6Address.IP6Byte).into())
        }
        _ => return None,
    };
    Some(Record {
        owner,
        ttl: (*record).dwTtl,
        data,
    })
}

// SAFETY: DNSAPI provides a live result header and a caller-owned record list.
// Each DnsRecordCopyEx result is separately owned and released after decoding.
unsafe extern "system" fn on_records(
    context: *const c_void,
    _: *mut MDNS_QUERY_HANDLE,
    result: *mut DNS_QUERY_RESULT,
) {
    let Some(result) = result.as_ref() else {
        return;
    };
    let mut records = Vec::new();
    if result.QueryStatus == 0 {
        let mut next = result.pQueryRecords;
        while !next.is_null() {
            // The callback exposes an encoding-neutral record list. Use
            // DNSAPI to convert strings according to each record's flags.
            let copy = DnsRecordCopyEx(next, DnsCharSetUnicode, DnsCharSetUnicode);
            if !copy.is_null() {
                records.extend(read_record(copy.cast()));
                DnsFree(Some(copy.cast()), DnsFreeRecordList);
            }
            next = (*next).pNext;
        }
    }
    if !result.pQueryRecords.is_null() {
        DnsFree(Some(result.pQueryRecords.cast()), DnsFreeRecordList);
    }
    if result.QueryStatus != 0 {
        publish(
            context as usize,
            Event::RecordQueryFailed(result.QueryStatus),
        );
    } else if !records.is_empty() {
        publish(context as usize, Event::Records(records));
    }
}

fn interfaces() -> Result<HashMap<u32, GUID>, String> {
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    // SAFETY: GetIfTable2 initializes the output pointer on success.
    if unsafe { GetIfTable2(&mut table) }.0 != 0 || table.is_null() {
        return Err(UNAVAILABLE.into());
    }
    // SAFETY: The API owns a table with NumEntries initialized rows, which
    // are read before freeing the table once with its corresponding API.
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

struct AddressQuery {
    route: Route,
    a: AddressLookup,
    aaaa: AddressLookup,
}

struct AddressLookup {
    query: RecordQuery,
    records: AddressRecords,
}

impl AddressLookup {
    fn start(sender: &CallbackSender, interface: u32, name: &str, kind: u16) -> Option<Self> {
        Some(Self {
            query: RecordQuery::start(sender, interface, name, kind)?,
            records: AddressRecords::default(),
        })
    }
}

struct Service {
    srv: RecordQuery,
    txt: RecordQuery,
    records: ServiceRecords,
    addresses: Option<AddressQuery>,
    name: String,
    expires: Instant,
}

impl Service {
    fn update(&mut self, token: usize, records: &[Record], owner: &str, now: Instant) {
        for record in records {
            let name = record.owner.trim_end_matches('.');
            match &record.data {
                RecordData::Target(target)
                    if token == self.srv.token && name.eq_ignore_ascii_case(owner) =>
                {
                    self.records.targets.update(target.clone(), record.ttl, now);
                }
                RecordData::Text(text)
                    if token == self.txt.token && name.eq_ignore_ascii_case(owner) =>
                {
                    self.records
                        .properties
                        .update(text.clone(), record.ttl, now);
                }
                RecordData::Address(ip) => {
                    if let Some(addresses) = &mut self.addresses {
                        let query = if ip.is_ipv4() {
                            &mut addresses.a
                        } else {
                            &mut addresses.aaaa
                        };
                        if token == query.query.token
                            && name.eq_ignore_ascii_case(&addresses.route.target.name)
                        {
                            query.records.update(*ip, record.ttl, now);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn query_failed(&mut self, token: usize, status: i32) {
        if token == self.srv.token {
            self.records.targets = Records::default();
        } else if token == self.txt.token {
            self.records.properties = Records::default();
        } else if let Some(addresses) = &mut self.addresses {
            for lookup in [&mut addresses.a, &mut addresses.aaaa] {
                if token == lookup.query.token {
                    lookup.records.reset(status == DNS_INFO_NO_RECORDS);
                }
            }
        }
    }

    fn refresh(&mut self, sender: &CallbackSender, interface: u32, now: Instant) {
        let route = self.records.route(now);
        if self.addresses.as_ref().map(|active| &active.route) == route.as_ref() {
            return;
        }
        self.addresses = route.and_then(|route| {
            let name = format!("{}.", route.target.name);
            Some(AddressQuery {
                a: AddressLookup::start(sender, interface, &name, DNS_TYPE_A.0)?,
                aaaa: AddressLookup::start(sender, interface, &name, DNS_TYPE_AAAA.0)?,
                route,
            })
        });
    }

    fn address(&self, interface: u32, now: Instant) -> Option<SocketAddr> {
        let addresses = self.addresses.as_ref()?;
        self.records.endpoint(
            &addresses.route,
            [&addresses.a.records, &addresses.aaaa.records],
            interface,
            now,
        )
    }
}

pub(super) fn browse() -> Result<Vec<RioHost>, String> {
    let suffix = format!(".{SERVICE_TYPE}.local");
    let query: Vec<_> = format!("{SERVICE_TYPE}.local.\0").encode_utf16().collect();
    let (sender, receiver) = mpsc::channel();
    let initial_interfaces = interfaces()?;
    let mut browsers = HashMap::new();
    for &interface in initial_interfaces.keys() {
        let mut browse = Request::new(&sender);
        let params = DNS_SERVICE_BROWSE_REQUEST {
            Version: 1,
            InterfaceIndex: interface,
            QueryName: PCWSTR(query.as_ptr()),
            Anonymous: DNS_SERVICE_BROWSE_REQUEST_0 {
                pBrowseCallback: Some(on_browse),
            },
            pQueryContext: browse.token as *mut c_void,
        };
        // SAFETY: The name stays alive for all requests, and DNSAPI initializes
        // the cancellation handle for this request before returning pending.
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
                    if let (Some(srv), Some(txt)) = (
                        RecordQuery::start(&sender, interface, &name, DNS_TYPE_SRV.0),
                        RecordQuery::start(&sender, interface, &name, DNS_TYPE_TEXT.0),
                    ) {
                        services.insert(
                            service_key,
                            Service {
                                srv,
                                txt,
                                records: ServiceRecords::default(),
                                addresses: None,
                                name: display_name,
                                expires,
                            },
                        );
                    }
                }
            }
            Ok((token, Event::Records(records))) => {
                let now = Instant::now();
                for ((interface, key), service) in &mut services {
                    service.update(token, &records, key, now);
                    service.refresh(&sender, *interface, now);
                }
            }
            Ok((token, Event::RecordQueryFailed(status))) => {
                let now = Instant::now();
                for ((interface, _), service) in &mut services {
                    service.query_failed(token, status);
                    service.refresh(&sender, *interface, now);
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
            let address = service.address(interface, now)?.to_string();
            Some(RioHost {
                name: service.name,
                address,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::NetworkManagement::Dns::DNS_RECORDW_0;

    #[test]
    fn txt_reads_the_declared_pointer_tail() {
        let offset = offset_of!(DNS_TXT_DATAW, pStringArray);
        let data_len = offset + 2 * size_of::<PWSTR>();
        assert!(data_len <= size_of::<DNS_RECORDW_0>());
        let mut first: Vec<_> = "version=1".encode_utf16().chain([0]).collect();
        let mut second: Vec<_> = "addr=192.168.1.7".encode_utf16().chain([0]).collect();
        let mut record = DNS_RECORDW {
            wDataLength: data_len as u16,
            ..Default::default()
        };
        let raw = ptr::from_mut(&mut record);
        // SAFETY: The checked union extent and its alignment cover the
        // declared TXT tail. Both UTF-16 strings live through both decodes.
        unsafe {
            let data = ptr::addr_of_mut!((*raw).Data).cast::<u8>();
            data.cast::<u32>().write(2);
            let entries = data.add(offset).cast::<PWSTR>();
            entries.write(PWSTR(first.as_mut_ptr()));
            entries.add(1).write(PWSTR(second.as_mut_ptr()));
            assert_eq!(
                txt(raw).as_deref(),
                Some(b"\x09version=1\x10addr=192.168.1.7".as_slice()),
            );
            (*raw).wDataLength = (data_len - size_of::<PWSTR>()) as u16;
            assert!(txt(raw).is_none());
        }
    }
}
