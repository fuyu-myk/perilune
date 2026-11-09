//! Host protocol frames: payloads that decode must encode back to the same message,
//! and a stream of frames is read until it ends or fails, never panicking.

#![no_main]

use libfuzzer_sys::fuzz_target;
use perilune_proto::{ClientMessage, HostMessage, decode, encode, read_frame};
use serde::{Serialize, de::DeserializeOwned};

fuzz_target!(|data: &[u8]| {
    round_trip::<ClientMessage>(data);
    round_trip::<HostMessage>(data);
    read_all::<ClientMessage>(data);
    read_all::<HostMessage>(data);
});

fn round_trip<T>(payload: &[u8])
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let Ok(message) = decode::<T>(payload) else {
        return;
    };
    let frame = encode(&message).expect("a decoded message encodes");
    assert_eq!(
        decode::<T>(&frame[4..]).expect("its encoding decodes"),
        message
    );
}

fn read_all<T: DeserializeOwned>(mut wire: &[u8]) {
    while let Ok(Some(_)) = read_frame::<_, T>(&mut wire) {}
}
