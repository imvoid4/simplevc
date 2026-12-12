use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, AeadCore, Generate, Key, KeyInit},
};

pub struct E2EE {
    cipher: ChaCha20Poly1305,
}

impl E2EE {
    pub fn new() -> Self {
        let key = Key::<ChaCha20Poly1305>::generate();

        Self {
            cipher: ChaCha20Poly1305::new(&key),
        }
    }

    pub fn encrypt(&self, plaintext: impl AsRef<[u8]>) -> Result<Vec<u8>, anyhow::Error> {
        let nonce = Nonce::generate();
        let ciphertext = self.cipher.encrypt(&nonce, plaintext.as_ref())?;
        Ok(ciphertext)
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
