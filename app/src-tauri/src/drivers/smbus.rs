//! Interfaccia minima di un bus SMBus: abbastanza per i driver, indipendente da come si arriva
//! all'hardware (così i driver si possono provare con un bus finto).

#[derive(Debug, Clone)]
pub enum SmbusError {
    /// Nessuna risposta dal dispositivo a quell'indirizzo (non c'è, o non è pronto).
    Io(String),
    /// Un altro programma sta usando il bus.
    Busy,
}

impl std::fmt::Display for SmbusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Busy => write!(f, "il bus SMBus è occupato da un altro programma"),
        }
    }
}

impl std::error::Error for SmbusError {}

/// Tiene occupato il bus finché non esce di scope.
pub struct Transaction<'a>(&'a dyn Smbus);

impl<'a> Transaction<'a> {
    pub fn start(bus: &'a dyn Smbus) -> Result<Self, SmbusError> {
        bus.begin()?;
        Ok(Self(bus))
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

pub trait Smbus {
    /// Inizia una sequenza di trasferimenti che nessun altro programma deve interrompere
    /// (le letture a flusso dei moduli RAM si rovinano se qualcuno si intromette).
    /// Si può annidare; ogni `begin` va chiuso da un `end` (usa [`Transaction`]).
    fn begin(&self) -> Result<(), SmbusError> {
        Ok(())
    }
    fn end(&self) {}

    fn read_byte_data(&self, addr: u8, command: u8) -> Result<u8, SmbusError>;
    fn write_byte_data(&self, addr: u8, command: u8, value: u8) -> Result<(), SmbusError>;
    fn write_word_data(&self, addr: u8, command: u8, value: u16) -> Result<(), SmbusError>;
    /// Al massimo 32 byte.
    fn write_block_data(&self, addr: u8, command: u8, data: &[u8]) -> Result<(), SmbusError>;
}
