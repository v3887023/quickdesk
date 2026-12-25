use anyhow::{anyhow, bail, Result};
use blake2::{
    digest::{consts::U32, Mac},
    Blake2bMac,
};
use bytes::{BufMut, BytesMut};
use crypto_box::{PublicKey as BoxPublicKey, SalsaBox, SecretKey as BoxSecretKey};
use crypto_secretbox::{
    aead::{Aead, KeyInit},
    Key as SecretKey, Nonce as SecretNonce, XSalsa20Poly1305,
};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use sha2::{Digest, Sha256};

type Blake2b256Mac = Blake2bMac<U32>;

pub const KX_VERSION_LATEST: u32 = 1;
const KX_SPLIT_CONTEXT: &[u8] = b"rdkx-spl";
const KX_SPLIT_INITIATOR: u8 = 1;
const KX_SPLIT_RESPONDER: u8 = 2;

#[inline]
pub fn kx_version_for(advertised: u32) -> u32 {
    advertised.min(KX_VERSION_LATEST)
}

pub struct KxTranscript<'a> {
    pub initiator_pk: &'a [u8],
    pub responder_pk: &'a [u8],
    pub advertised: u32,
    pub picked: u32,
}

pub fn generate_ed25519_keypair() -> ([u8; 32], [u8; 32]) {
    let mut sk = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut sk);
    let signing = SigningKey::from_bytes(&sk);
    let pk = signing.verifying_key().to_bytes();
    (sk, pk)
}

pub fn ed25519_pubkey_from_secret(sk: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(sk).verifying_key().to_bytes()
}

/// Sign payload in NaCl `crypto_sign` attached format (`64-byte Ed25519 sig || payload`).
pub fn sign_ed25519_attached(payload: &[u8], sk: &[u8; 32]) -> Vec<u8> {
    let signing = SigningKey::from_bytes(sk);
    let sig = signing.sign(payload);
    let mut out = Vec::with_capacity(64 + payload.len());
    out.extend_from_slice(&sig.to_bytes());
    out.extend_from_slice(payload);
    out
}

/// Verify a NaCl `crypto_sign` attached message (`64-byte Ed25519 sig || payload`).
pub fn verify_ed25519_signed<'a>(signed: &'a [u8], pk: &[u8; 32]) -> Result<&'a [u8]> {
    if signed.len() < 64 {
        bail!("Signed message too short");
    }
    let vk = VerifyingKey::from_bytes(pk).map_err(|_| anyhow!("Invalid Ed25519 public key"))?;
    let sig = Signature::from_slice(&signed[..64]).map_err(|_| anyhow!("Invalid signature"))?;
    vk.verify(&signed[64..], &sig)
        .map_err(|_| anyhow!("Signature mismatch"))?;
    Ok(&signed[64..])
}

pub fn sign_ed25519_detached(payload: &[u8], sk: &[u8; 32]) -> Vec<u8> {
    let signing = SigningKey::from_bytes(sk);
    signing.sign(payload).to_bytes().to_vec()
}

pub fn verify_ed25519_detached(payload: &[u8], sig_bytes: &[u8], pk: &[u8; 32]) -> Result<()> {
    if sig_bytes.len() != 64 {
        bail!("Invalid detached signature length");
    }
    let vk = VerifyingKey::from_bytes(pk).map_err(|_| anyhow!("Invalid Ed25519 public key"))?;
    let sig = Signature::from_slice(sig_bytes).map_err(|_| anyhow!("Invalid signature"))?;
    vk.verify(payload, &sig)
        .map_err(|_| anyhow!("Detached signature mismatch"))
}

pub fn generate_x25519_keypair() -> (BoxSecretKey, [u8; 32]) {
    let mut rng = rand::thread_rng();
    let sk = BoxSecretKey::generate(&mut rng);
    let pk = *sk.public_key().as_bytes();
    (sk, pk)
}

/// Create ephemeral X25519 keypair + random 32-byte symmetric key sealed to `their_pk_b`.
pub fn create_symmetric_key_msg(their_pk_b: [u8; 32]) -> Result<(Vec<u8>, Vec<u8>, [u8; 32])> {
    let their_pk = BoxPublicKey::from(their_pk_b);
    let mut rng = rand::thread_rng();
    let our_sk = BoxSecretKey::generate(&mut rng);
    let our_pk = our_sk.public_key();

    let mut sym_key = [0u8; 32];
    rng.fill_bytes(&mut sym_key);

    let salsa_box = SalsaBox::new(&their_pk, &our_sk);
    let zero_nonce = [0u8; 24];
    let sealed = salsa_box
        .encrypt(&zero_nonce.into(), &sym_key[..])
        .map_err(|_| anyhow!("Box encryption failed"))?;

    Ok((our_pk.as_bytes().to_vec(), sealed, sym_key))
}

/// Responder side: open the sealed 32-byte symmetric key sent by initiator.
pub fn open_symmetric_key_msg(
    sealed: &[u8],
    their_pk_bytes: &[u8],
    our_sk: &BoxSecretKey,
) -> Result<[u8; 32]> {
    if their_pk_bytes.len() != 32 {
        bail!("Invalid initiator X25519 public key length");
    }
    let mut pk_arr = [0u8; 32];
    pk_arr.copy_from_slice(their_pk_bytes);
    let their_pk = BoxPublicKey::from(pk_arr);
    let salsa_box = SalsaBox::new(&their_pk, our_sk);
    let zero_nonce = [0u8; 24];
    let plain = salsa_box
        .decrypt(&zero_nonce.into(), sealed)
        .map_err(|_| anyhow!("Box decryption failed"))?;
    if plain.len() != 32 {
        bail!("Invalid decrypted symmetric key length");
    }
    let mut sym_key = [0u8; 32];
    sym_key.copy_from_slice(&plain);
    Ok(sym_key)
}

/// RustDesk 1.5.5 password hash: SHA256(SHA256(password || salt) || challenge)
pub fn hash_password(password: &str, salt: &str, challenge: &str) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let mut h1 = Sha256::new();
    h1.update(password.as_bytes());
    h1.update(salt.as_bytes());
    let first = h1.finalize();

    let mut h2 = Sha256::new();
    h2.update(&first[..]);
    h2.update(challenge.as_bytes());
    h2.finalize().to_vec()
}

#[derive(Clone)]
pub struct Encrypt {
    send_key: [u8; 32],
    send_seq: u64,
    recv_seq: u64,
    recv_key: Option<[u8; 32]>,
}

impl Encrypt {
    pub fn new(key: [u8; 32]) -> Self {
        Self {
            send_key: key,
            send_seq: 0,
            recv_seq: 0,
            recv_key: None,
        }
    }

    pub fn new_split(key: [u8; 32], is_initiator: bool, t: &KxTranscript) -> Result<Self> {
        let initiator = Self::derive_subkey(&key, KX_SPLIT_INITIATOR, t)?;
        let responder = Self::derive_subkey(&key, KX_SPLIT_RESPONDER, t)?;
        Ok(if is_initiator {
            Self {
                send_key: initiator,
                send_seq: 0,
                recv_seq: 0,
                recv_key: Some(responder),
            }
        } else {
            Self {
                send_key: responder,
                send_seq: 0,
                recv_seq: 0,
                recv_key: Some(initiator),
            }
        })
    }

    fn derive_subkey(key: &[u8; 32], direction: u8, t: &KxTranscript) -> Result<[u8; 32]> {
        if t.initiator_pk.len() != 32 || t.responder_pk.len() != 32 {
            bail!("Key exchange transcript has invalid public key length");
        }
        let mut h = <Blake2b256Mac as Mac>::new_from_slice(key)
            .map_err(|_| anyhow!("Key derivation init failed"))?;
        for part in [
            KX_SPLIT_CONTEXT,
            &[direction],
            &t.advertised.to_le_bytes(),
            &t.picked.to_le_bytes(),
            t.initiator_pk,
            t.responder_pk,
        ] {
            h.update(part);
        }
        let mut subkey = [0u8; 32];
        subkey.copy_from_slice(&h.finalize().into_bytes());
        Ok(subkey)
    }

    fn make_nonce(seqnum: u64) -> SecretNonce {
        let mut nonce = [0u8; 24];
        nonce[..8].copy_from_slice(&seqnum.to_le_bytes());
        *SecretNonce::from_slice(&nonce)
    }

    pub fn enc(&mut self, data: &[u8]) -> Vec<u8> {
        self.send_seq += 1;
        let nonce = Self::make_nonce(self.send_seq);
        let cipher = XSalsa20Poly1305::new(SecretKey::from_slice(&self.send_key));
        cipher
            .encrypt(&nonce, data)
            .expect("XSalsa20Poly1305 encrypt cannot fail")
    }

    pub fn dec(&mut self, bytes: &mut BytesMut) -> Result<()> {
        if bytes.len() <= 1 {
            return Ok(());
        }
        self.recv_seq += 1;
        let nonce = Self::make_nonce(self.recv_seq);
        let k = self.recv_key.as_ref().unwrap_or(&self.send_key);
        let cipher = XSalsa20Poly1305::new(SecretKey::from_slice(k));
        let plain = cipher
            .decrypt(&nonce, &bytes[..])
            .map_err(|_| anyhow!("Decryption error"))?;
        bytes.clear();
        bytes.put_slice(&plain);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{:02x}", x)).collect()
    }

    #[test]
    fn test_wire_vectors_match_rustdesk_155() {
        let key = [0x11u8; 32];
        assert_eq!(
            to_hex(&Encrypt::new(key).enc(b"hello")),
            "3b768f827fdcc4af555b9e42533be6611e2c333481"
        );

        let mut t = KxTranscript {
            initiator_pk: &[0x22u8; 32],
            responder_pk: &[0x33u8; 32],
            advertised: 1,
            picked: 1,
        };
        let enc = Encrypt::new_split(key, true, &t).unwrap();
        assert_eq!(
            to_hex(&enc.send_key),
            "c189ec6e1935c0751cfc85a0f075405cae507d7925bb19687caf56cbb54e0ecf"
        );
        assert_eq!(
            to_hex(&enc.recv_key.unwrap()),
            "8a62648e9195cb10ea900c0a24d2a166c1e982347a2dc6833c3e756bf5715d36"
        );

        t.advertised = 3;
        let enc2 = Encrypt::new_split(key, true, &t).unwrap();
        assert_eq!(
            to_hex(&enc2.send_key),
            "25b0778ae600f9731c7fa457d1cc5d40071b0aa3d34c90b53e1d5344b0e7123a"
        );
        assert_eq!(
            to_hex(&enc2.recv_key.unwrap()),
            "5bbde0ac6a708d4cd1ff807125d79cb6030bde62f7a66b6cc1a79e31bd657756"
        );
    }

    #[test]
    fn test_box_and_ed25519_handshake_round_trip() {
        let (host_sk, host_pk) = generate_ed25519_keypair();
        let (eph_sk, eph_pk) = generate_x25519_keypair();

        let signed = sign_ed25519_attached(&eph_pk, &host_sk);
        let verified = verify_ed25519_signed(&signed, &host_pk).unwrap();
        assert_eq!(verified, &eph_pk[..]);

        let (init_pk, sealed, sym_init) = create_symmetric_key_msg(eph_pk).unwrap();
        let sym_resp = open_symmetric_key_msg(&sealed, &init_pk, &eph_sk).unwrap();
        assert_eq!(sym_init, sym_resp);

        let (client_sk, client_pk) = generate_ed25519_keypair();
        let sig = sign_ed25519_detached(b"challenge-123", &client_sk);
        verify_ed25519_detached(b"challenge-123", &sig, &client_pk).unwrap();
    }

    #[test]
    fn test_split_round_trip() {
        let key = [0x42u8; 32];
        let t = KxTranscript {
            initiator_pk: &[1u8; 32],
            responder_pk: &[2u8; 32],
            advertised: 1,
            picked: 1,
        };
        let mut init = Encrypt::new_split(key, true, &t).unwrap();
        let mut resp = Encrypt::new_split(key, false, &t).unwrap();
        let sealed = init.enc(b"rustdesk-1.5.5");
        let mut buf = BytesMut::from(&sealed[..]);
        resp.dec(&mut buf).unwrap();
        assert_eq!(&buf[..], b"rustdesk-1.5.5");
    }
}
