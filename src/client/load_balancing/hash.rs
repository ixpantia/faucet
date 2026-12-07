use std::net::IpAddr;
use uuid::Uuid;

/// Mix a 64-bit value so that small changes produce well-distributed hashes.
fn mix64(mut value: u64) -> u64 {
    value ^= value >> 33;
    value = value.wrapping_mul(0xff51afd7ed558ccd);
    value ^= value >> 33;
    value = value.wrapping_mul(0xc4ceb9fe1a85ec53);
    value ^= value >> 33;
    value
}

fn hash_to_index(hash: u64, length: usize) -> usize {
    (hash % length as u64) as usize
}

pub(crate) fn ip_to_index(ip: IpAddr, length: usize) -> usize {
    let bits = match ip {
        IpAddr::V4(ip) => ip.to_bits() as u64,
        IpAddr::V6(ip) => ip.to_bits() as u64,
    };
    hash_to_index(mix64(bits), length)
}

pub(crate) fn uuid_to_index(id: Uuid, length: usize) -> usize {
    hash_to_index(mix64(id.as_u128() as u64), length)
}
