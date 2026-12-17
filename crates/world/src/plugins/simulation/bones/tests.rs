use super::*;
#[test]
fn rig_digest_words() {
    let id = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    assert_eq!(asset::words(id).unwrap()[0], 0x03020100);
    assert_eq!(asset::words(id).unwrap()[7], 0x1f1e1d1c);
    assert!(asset::words(&id[2..]).is_err());
    assert!(asset::words(&id.to_uppercase()).is_err());
}
