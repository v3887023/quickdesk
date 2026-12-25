use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

pub struct AddrMangle;

impl AddrMangle {
    pub fn decode(bytes: &[u8]) -> SocketAddr {
        if bytes.len() > 16 {
            if bytes.len() != 18 {
                return SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0);
            }
            let port = u16::from_le_bytes([bytes[16], bytes[17]]);
            let mut ip_bytes = [0u8; 16];
            ip_bytes.copy_from_slice(&bytes[..16]);
            return SocketAddr::new(IpAddr::V6(Ipv6Addr::from(ip_bytes)), port);
        }
        let mut padded = [0u8; 16];
        padded[..bytes.len()].copy_from_slice(bytes);
        let number = u128::from_le_bytes(padded);
        let tm = (number >> 17) & (u32::MAX as u128);
        let ip = (((number >> 49).wrapping_sub(tm)) as u32).to_le_bytes();
        let port = ((number & 0xFFFFFF).wrapping_sub(tm & 0xFFFF)) as u16;
        SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port)
    }

    pub fn encode(addr: SocketAddr) -> Vec<u8> {
        match addr {
            SocketAddr::V4(addr_v4) => {
                let tm = 12345678u128;
                let ip = u32::from_le_bytes(addr_v4.ip().octets()) as u128;
                let port = addr_v4.port() as u128;
                let v = ((ip + tm) << 49) | (tm << 17) | (port + (tm & 0xFFFF));
                let bytes = v.to_le_bytes();
                let mut n_padding = 0;
                for i in bytes.iter().rev() {
                    if *i == 0 {
                        n_padding += 1;
                    } else {
                        break;
                    }
                }
                bytes[..(16 - n_padding)].to_vec()
            }
            SocketAddr::V6(addr_v6) => {
                let mut x = addr_v6.ip().octets().to_vec();
                x.extend_from_slice(&addr_v6.port().to_le_bytes());
                x
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_addr_mangle_v4_v6() {
        let v4: SocketAddr = "120.77.250.129:21116".parse().unwrap();
        let enc = AddrMangle::encode(v4);
        assert_eq!(AddrMangle::decode(&enc), v4);

        let v6: SocketAddr = "[2001:db8::1]:21116".parse().unwrap();
        let enc6 = AddrMangle::encode(v6);
        assert_eq!(AddrMangle::decode(&enc6), v6);
    }
}
