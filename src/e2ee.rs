use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, AeadCore, Generate, Key, KeyInit},
};

pub struct E2EE {
    cipher: ChaCha20Poly1305,
}

impl E2EE {
    pub fn new(key: impl AsRef<[u8]>) -> Self {
        let key_bytes: [u8; 32] = key
            .as_ref()
            .try_into()
            .expect("Key must be exactly 32 bytes");

        let key = Key::<ChaCha20Poly1305>::from(key_bytes);

        Self {
            cipher: ChaCha20Poly1305::new(&key),
        }
    }

    pub fn encrypt(&self, plaintext: impl AsRef<[u8]>) -> Result<Vec<u8>, anyhow::Error> {
        let nonce = Nonce::generate();
        let ciphertext = self.cipher.encrypt(&nonce, plaintext.as_ref())?;

        let mut output = nonce.to_vec();
        output.extend_from_slice(&ciphertext);

        Ok(output)
    }

    pub fn decrypt(
        &self,
        ciphertext: &impl AsRef<[u8]>,
        nonce: &Nonce,
    ) -> Result<Vec<u8>, anyhow::Error> {
        let plaintext = self.cipher.decrypt(&nonce, ciphertext.as_ref())?;
        Ok(plaintext)
    }
}
