//! NAT-PMP and the UPnP-IGD strings a phone sends.
//!
//! NAT-PMP is the twelve-byte UDP mapping from RFC 6886. UPnP here is the SOAP
//! body, the description search, and the SSDP `M-SEARCH` line. Neither function
//! opens a socket. A mapping is only a port: the external address still comes
//! from STUN, and the engine pairs them.

/// The UDP port a NAT-PMP gateway listens on.
pub const NATPMP_PORT: u16 = 5351;

/// How many times a silent gateway is asked.
pub const NATPMP_ATTEMPTS: u8 = 3;

/// Gap between NAT-PMP attempts, in milliseconds.
pub const NATPMP_RETRY_MS: u64 = 250;

/// How long SSDP collection waits, in milliseconds.
pub const SSDP_WINDOW_MS: u64 = 2_000;

/// IGD service types, in the order the phone prefers them.
pub const UPNP_SERVICE_TYPES: [&str; 3] = [
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];

/// A granted forwarding. The address is not in this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortMapping {
    /// The port the router forwards.
    pub external_port: u16,
    /// Seconds the router promised. Zero means it asked for a permanent map.
    pub lifetime_seconds: u32,
}

/// Why a NAT-PMP datagram is not a granted mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NatpmpError {
    /// Shorter than the 16-byte mapping response.
    Short,
    /// The version byte was not 0.
    NotVersion0,
    /// The opcode was not a UDP mapping.
    UnexpectedOpcode,
    /// The gateway answered and refused. The code is the result field.
    Refused(u16),
}

/// A control endpoint taken from an IGD description.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpnpDevice {
    /// Absolute SOAP URL.
    pub control_url: String,
    /// The service type that endpoint implements.
    pub service_type: String,
}

/// Twelve-byte UDP mapping request. Opcode 0. Suggested port may differ later.
pub fn encode_natpmp_request(internal_port: u16, suggested: u16, lifetime: u32) -> [u8; 12] {
    let mut bytes = [0; 12];
    bytes[4..6].copy_from_slice(&internal_port.to_be_bytes());
    bytes[6..8].copy_from_slice(&suggested.to_be_bytes());
    bytes[8..12].copy_from_slice(&lifetime.to_be_bytes());
    bytes
}

/// Parse a mapping response. The external port is the router's, at bytes 10..12.
pub fn decode_natpmp_response(data: &[u8]) -> Result<PortMapping, NatpmpError> {
    if data.len() < 16 {
        return Err(NatpmpError::Short);
    }
    if data[0] != 0 {
        return Err(NatpmpError::NotVersion0);
    }
    if data[1] & 0x7f != 0 {
        return Err(NatpmpError::UnexpectedOpcode);
    }
    let result = u16::from_be_bytes([data[2], data[3]]);
    if result != 0 {
        return Err(NatpmpError::Refused(result));
    }
    let external_port = u16::from_be_bytes([data[10], data[11]]);
    let lifetime_seconds = u32::from_be_bytes([data[12], data[13], data[14], data[15]]);
    Ok(PortMapping {
        external_port,
        lifetime_seconds,
    })
}

/// Escape the five characters XML text cares about. Ampersand goes first.
pub fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// One SOAP envelope. Arguments are concatenated with no separator.
pub fn soap_envelope(action: &str, service_type: &str, arguments: &[(&str, &str)]) -> String {
    let mut body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service_type}\">"
    );
    for (name, value) in arguments {
        body.push('<');
        body.push_str(name);
        body.push('>');
        body.push_str(&escape_xml(value));
        body.push_str("</");
        body.push_str(name);
        body.push('>');
    }
    body.push_str(&format!("</u:{action}></s:Body></s:Envelope>"));
    body
}

/// `AddPortMapping` for a UDP forward. The external port is the one we ask for.
pub fn add_port_mapping_body(
    service_type: &str,
    external_port: u16,
    internal_port: u16,
    local_address: &str,
    lifetime_seconds: u32,
) -> String {
    let external = external_port.to_string();
    let internal = internal_port.to_string();
    let lifetime = lifetime_seconds.to_string();
    soap_envelope(
        "AddPortMapping",
        service_type,
        &[
            ("NewRemoteHost", ""),
            ("NewExternalPort", &external),
            ("NewProtocol", "UDP"),
            ("NewInternalPort", &internal),
            ("NewInternalClient", local_address),
            ("NewEnabled", "1"),
            ("NewPortMappingDescription", "mizar-net"),
            ("NewLeaseDuration", &lifetime),
        ],
    )
}

/// The `errorCode` text inside a UPnP fault, or `unknown` when the tag is absent.
pub fn upnp_error_code(xml: &str) -> String {
    let Some(start) = xml
        .find("<errorCode>")
        .map(|index| index + "<errorCode>".len())
    else {
        return "unknown".to_string();
    };
    let Some(end) = xml[start..].find("</errorCode>").map(|index| start + index) else {
        return "unknown".to_string();
    };
    xml[start..end].trim().to_string()
}

/// The first preferred service that publishes a control URL inside its block.
pub fn parse_description(xml: &str, location: &str) -> Option<UpnpDevice> {
    for service_type in UPNP_SERVICE_TYPES {
        let marker = format!("<serviceType>{service_type}</serviceType>");
        let Some(type_at) = xml.find(&marker) else {
            continue;
        };
        let after_type = type_at + marker.len();
        let window_end = xml[after_type..]
            .find("</service>")
            .map(|index| after_type + index)
            .unwrap_or(xml.len());
        let window = &xml[after_type..window_end];
        let Some(url_at) = window.find("<controlURL>") else {
            continue;
        };
        let value_at = url_at + "<controlURL>".len();
        let Some(value_end) = window[value_at..].find("</controlURL>") else {
            continue;
        };
        let path = window[value_at..value_at + value_end].trim();
        let Some(control_url) = resolve_control_url(location, path) else {
            continue;
        };
        return Some(UpnpDevice {
            control_url,
            service_type: service_type.to_string(),
        });
    }
    None
}

/// Resolve a control path against the description URL.
pub fn resolve_control_url(location: &str, path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if path.contains("://") {
        return Some(path.to_string());
    }
    let base = location.trim();
    let scheme_end = base.find("://")?;
    let after_scheme = &base[scheme_end + 3..];
    let slash = after_scheme.find(['/', '?', '#']);
    let authority = &after_scheme[..slash.unwrap_or(after_scheme.len())];
    if authority.is_empty() {
        return None;
    }
    let prefix = &base[..scheme_end + 3];
    if path.starts_with('/') {
        return Some(format!("{prefix}{authority}{path}"));
    }
    let base_path = match slash {
        Some(index) if after_scheme[index..].starts_with('/') => &after_scheme[index..],
        _ => "",
    };
    let directory = match base_path.rfind('/') {
        Some(index) => &base_path[..=index],
        None => "/",
    };
    Some(format!("{prefix}{authority}{directory}{path}"))
}

/// SSDP search for `WANIPConnection:1`, the type the phone multicasts.
pub fn ssdp_search() -> String {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {}\r\n\r\n",
        UPNP_SERVICE_TYPES[1]
    )
}

/// The `LOCATION` header of an SSDP reply.
pub fn ssdp_location(text: &str) -> Option<String> {
    for line in text.split("\r\n") {
        let mut parts = line.splitn(2, ':');
        let name = parts.next()?.trim();
        if !name.eq_ignore_ascii_case("location") {
            continue;
        }
        let value = parts.next()?.trim();
        if value.is_empty() {
            return None;
        }
        return Some(value.to_string());
    }
    None
}

/// Half the lease, and at least one second. Zero lifetime does not renew.
pub fn renew_interval_ms(lifetime_seconds: u32) -> u64 {
    if lifetime_seconds == 0 {
        return 0;
    }
    u64::from(lifetime_seconds / 2).max(1).saturating_mul(1_000)
}

#[cfg(test)]
mod tests {
    use super::{
        add_port_mapping_body, decode_natpmp_response, encode_natpmp_request, escape_xml,
        parse_description, renew_interval_ms, resolve_control_url, ssdp_location, ssdp_search,
        upnp_error_code, NatpmpError, PortMapping, UPNP_SERVICE_TYPES,
    };

    #[test]
    fn natpmp_request_is_twelve_bytes_and_the_response_uses_the_router_port() {
        let request = encode_natpmp_request(0x1234, 0x1234, 3_600);
        assert_eq!(request.len(), 12);
        assert_eq!(&request[..4], &[0, 0, 0, 0]);
        assert_eq!(&request[4..8], &[0x12, 0x34, 0x12, 0x34]);
        assert_eq!(&request[8..], &3_600u32.to_be_bytes());

        let mut response = vec![0, 0x80, 0, 0, 0, 0, 0, 1, 0x12, 0x34];
        response.extend_from_slice(&40_000u16.to_be_bytes());
        response.extend_from_slice(&120u32.to_be_bytes());
        assert_eq!(
            decode_natpmp_response(&response).unwrap(),
            PortMapping {
                external_port: 40_000,
                lifetime_seconds: 120,
            }
        );
    }

    #[test]
    fn natpmp_rejects_a_short_a_refusal_and_a_foreign_opcode() {
        assert_eq!(decode_natpmp_response(&[0; 15]), Err(NatpmpError::Short));
        let mut refused = [0; 16];
        refused[1] = 0x80;
        refused[3] = 2;
        assert_eq!(
            decode_natpmp_response(&refused),
            Err(NatpmpError::Refused(2))
        );
        refused[1] = 0x81;
        refused[3] = 0;
        assert_eq!(
            decode_natpmp_response(&refused),
            Err(NatpmpError::UnexpectedOpcode)
        );
        refused[0] = 1;
        refused[1] = 0x80;
        assert_eq!(
            decode_natpmp_response(&refused),
            Err(NatpmpError::NotVersion0)
        );
    }

    #[test]
    fn xml_escape_and_add_mapping_keep_the_phone_argument_order() {
        assert_eq!(escape_xml(r#"a&b<c>"'"#), "a&amp;b&lt;c&gt;&quot;&apos;");
        let body = add_port_mapping_body(UPNP_SERVICE_TYPES[1], 9_000, 9_000, "192.168.1.20", 0);
        assert!(body.contains(
            "<u:AddPortMapping xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">"
        ));
        assert!(
            body.contains("<NewExternalPort>9000</NewExternalPort><NewProtocol>UDP</NewProtocol>")
        );
        assert!(body.contains("<NewInternalClient>192.168.1.20</NewInternalClient>"));
        assert!(body.contains("<NewPortMappingDescription>mizar-net</NewPortMappingDescription>"));
        assert!(body.contains("<NewLeaseDuration>0</NewLeaseDuration>"));
        assert!(body.starts_with("<?xml version=\"1.0\"?><s:Envelope "));
        assert!(body.contains(" s:encodingStyle="));
    }

    #[test]
    fn description_prefers_version_two_and_resolves_a_relative_path() {
        let xml = "\
<root><service>\
<serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>\
<controlURL>/ctl/v1</controlURL></service>\
<service>\
<serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>\
<controlURL>http://192.168.1.1:49000/v2</controlURL></service></root>";
        let device = parse_description(xml, "http://192.168.1.1:49000/igd.xml").unwrap();
        assert_eq!(device.control_url, "http://192.168.1.1:49000/v2");
        assert_eq!(device.service_type, UPNP_SERVICE_TYPES[0]);

        let only_v1 = "\
<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>\
<controlURL>ctl/IPConn</controlURL></service>";
        let device = parse_description(only_v1, "http://192.168.1.1:49000/root/igd.xml").unwrap();
        assert_eq!(
            device.control_url,
            "http://192.168.1.1:49000/root/ctl/IPConn"
        );
        assert_eq!(
            resolve_control_url("http://192.168.1.1:49000/igd.xml", "/ctl"),
            Some("http://192.168.1.1:49000/ctl".to_string())
        );
    }

    #[test]
    fn ssdp_and_faults_match_the_phone_text() {
        let search = ssdp_search();
        assert!(search.contains("ST: urn:schemas-upnp-org:service:WANIPConnection:1\r\n\r\n"));
        assert!(search.starts_with("M-SEARCH * HTTP/1.1\r\n"));
        let reply =
            "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.1:49000/igd.xml\r\nST: x\r\n\r\n";
        assert_eq!(
            ssdp_location(reply).as_deref(),
            Some("http://192.168.1.1:49000/igd.xml")
        );
        assert_eq!(upnp_error_code("<errorCode> 718 </errorCode>"), "718");
        assert_eq!(upnp_error_code("no code"), "unknown");
        assert_eq!(renew_interval_ms(0), 0);
        assert_eq!(renew_interval_ms(1), 1_000);
        assert_eq!(renew_interval_ms(10), 5_000);
    }
}
