use soroban_sdk::{contract, contractimpl, contracttype, Address, Env, String, Vec};

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RevocationReason {
    KeyCompromise,
    CACompromise,
    AffiliationChanged,
    Superseded,
    CessationOfOperation,
    CertificateHold,
    PrivilegeWithdrawn,
    AACompromise,
    Other(String),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevocationInfo {
    pub certificate_id: String,
    pub reason: RevocationReason,
    pub issuer: Address,
    pub revocation_date: u64,
    pub revoked_by: Address,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CRLInfo {
    pub issuer: Address,
    pub revoked_count: u32,
    pub crl_number: u64,
    pub this_update: u64,
    pub next_update: u64,
    pub merkle_root: String,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
enum CRLDataKey {
    Issuer,
    Info,
    Revocation(String),
    RevokedIds,
}

#[contract]
pub struct CRLContract;

#[contractimpl]
impl CRLContract {
    /// Initialize the CRL contract with an issuer.
    pub fn initialize(env: Env, issuer: Address) {
        if env.storage().instance().has(&CRLDataKey::Issuer) {
            panic!("CRL already initialized");
        }

        env.storage().instance().set(&CRLDataKey::Issuer, &issuer);
        env.storage()
            .instance()
            .set(&CRLDataKey::RevokedIds, &Vec::<String>::new(&env));

        let crl_info = CRLInfo {
            issuer,
            revoked_count: 0,
            crl_number: 1,
            this_update: env.ledger().timestamp(),
            next_update: env.ledger().timestamp() + (7 * 24 * 60 * 60),
            merkle_root: build_merkle_root(&env, 1, 0),
        };

        env.storage().instance().set(&CRLDataKey::Info, &crl_info);
    }

    /// Revoke a certificate.
    pub fn revoke_certificate(
        env: Env,
        certificate_id: String,
        reason: RevocationReason,
        _serial_number: Option<String>,
    ) {
        let issuer: Address = env
            .storage()
            .instance()
            .get(&CRLDataKey::Issuer)
            .expect("CRL not initialized");

        if env
            .storage()
            .instance()
            .has(&CRLDataKey::Revocation(certificate_id.clone()))
        {
            panic!("Certificate already revoked");
        }

        let revocation_info = RevocationInfo {
            certificate_id: certificate_id.clone(),
            reason,
            issuer: issuer.clone(),
            revocation_date: env.ledger().timestamp(),
            revoked_by: issuer,
        };

        env.storage().instance().set(
            &CRLDataKey::Revocation(certificate_id.clone()),
            &revocation_info,
        );

        let mut revoked_ids = get_revoked_ids(&env);
        if !revoked_ids.contains(&certificate_id) {
            revoked_ids.push_back(certificate_id);
            env.storage()
                .instance()
                .set(&CRLDataKey::RevokedIds, &revoked_ids);
        }

        let mut crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");
        update_crl_info(&env, &mut crl_info, &revoked_ids);
        env.storage().instance().set(&CRLDataKey::Info, &crl_info);
    }

    /// Unrevoke (remove) a certificate from the CRL.
    pub fn unrevoke_certificate(env: Env, certificate_id: String) {
        let issuer: Address = env
            .storage()
            .instance()
            .get(&CRLDataKey::Issuer)
            .expect("CRL not initialized");

        let revocation_info: RevocationInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Revocation(certificate_id.clone()))
            .expect("Certificate not found in revocation list");

        if revocation_info.issuer != issuer {
            panic!("Only the original issuer can unrevoke");
        }

        let mut revoked_ids = Vec::<String>::new(&env);
        for revoked_id in get_revoked_ids(&env).iter() {
            if revoked_id != certificate_id {
                revoked_ids.push_back(revoked_id);
            }
        }

        env.storage()
            .instance()
            .set(&CRLDataKey::RevokedIds, &revoked_ids);
        env.storage()
            .instance()
            .remove(&CRLDataKey::Revocation(certificate_id));

        let mut crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");
        update_crl_info(&env, &mut crl_info, &revoked_ids);
        env.storage().instance().set(&CRLDataKey::Info, &crl_info);
    }

    /// Check if a certificate is revoked.
    pub fn is_revoked(env: Env, certificate_id: String) -> bool {
        env.storage()
            .instance()
            .has(&CRLDataKey::Revocation(certificate_id))
    }

    /// Get revocation info for a specific certificate.
    pub fn get_revocation_info(env: Env, certificate_id: String) -> Option<RevocationInfo> {
        env.storage()
            .instance()
            .get(&CRLDataKey::Revocation(certificate_id))
    }

    /// Get total number of revoked certificates.
    pub fn get_revoked_count(env: Env) -> u32 {
        let crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");
        crl_info.revoked_count
    }

    /// Get CRL information.
    pub fn get_crl_info(env: Env) -> CRLInfo {
        env.storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found")
    }

    /// Get a paginated list of revoked certificates.
    pub fn get_revoked_certificates(env: Env, page: u32, limit: u32) -> Vec<RevocationInfo> {
        if limit == 0 {
            return Vec::new(&env);
        }

        let revoked_ids = get_revoked_ids(&env);
        let total = revoked_ids.len();
        let start = page.saturating_mul(limit);
        if start >= total {
            return Vec::new(&env);
        }

        let mut end = start.saturating_add(limit);
        if end > total {
            end = total;
        }

        let mut revoked = Vec::<RevocationInfo>::new(&env);
        let mut index = start;
        while index < end {
            if let Some(certificate_id) = revoked_ids.get(index) {
                if let Some(info) = env
                    .storage()
                    .instance()
                    .get::<_, RevocationInfo>(&CRLDataKey::Revocation(certificate_id))
                {
                    revoked.push_back(info);
                }
            }
            index += 1;
        }

        revoked
    }

    /// Verify a certificate against the current CRL.
    pub fn verify_certificate(env: Env, certificate_id: String) -> (bool, u64) {
        let crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");

        let is_revoked = env
            .storage()
            .instance()
            .has(&CRLDataKey::Revocation(certificate_id));

        (is_revoked, crl_info.crl_number)
    }

    /// Get the current Merkle root placeholder.
    pub fn get_merkle_root(env: Env) -> String {
        let crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");
        crl_info.merkle_root
    }

    /// Update CRL metadata such as next_update time.
    pub fn update_crl_metadata(env: Env, next_update: Option<u64>, _issuer: Option<Address>) {
        let mut crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");

        if let Some(new_next_update) = next_update {
            crl_info.next_update = new_next_update;
        }

        crl_info.crl_number += 1;
        crl_info.this_update = env.ledger().timestamp();
        crl_info.merkle_root =
            build_merkle_root(&env, crl_info.crl_number, get_revoked_ids(&env).len());

        env.storage().instance().set(&CRLDataKey::Info, &crl_info);
    }

    /// Check if CRL needs updating.
    pub fn needs_update(env: Env) -> bool {
        let crl_info: CRLInfo = env
            .storage()
            .instance()
            .get(&CRLDataKey::Info)
            .expect("CRL info not found");

        env.ledger().timestamp() >= crl_info.next_update
    }
}

fn get_revoked_ids(env: &Env) -> Vec<String> {
    env.storage()
        .instance()
        .get(&CRLDataKey::RevokedIds)
        .unwrap_or_else(|| Vec::new(env))
}

fn update_crl_info(env: &Env, crl_info: &mut CRLInfo, revoked_ids: &Vec<String>) {
    crl_info.revoked_count = revoked_ids.len();
    crl_info.crl_number += 1;
    crl_info.this_update = env.ledger().timestamp();
    crl_info.merkle_root = build_merkle_root(env, crl_info.crl_number, crl_info.revoked_count);
}

fn build_merkle_root(env: &Env, crl_number: u64, revoked_count: u32) -> String {
    let mut buffer = [0u8; 38];
    let mut len = 0usize;

    len = append_bytes(&mut buffer, len, b"root-");
    len = append_u64(&mut buffer, len, crl_number);
    len = append_bytes(&mut buffer, len, b"-");
    len = append_u64(&mut buffer, len, revoked_count as u64);

    String::from_bytes(env, &buffer[..len])
}

fn append_bytes(buffer: &mut [u8], start: usize, bytes: &[u8]) -> usize {
    let end = start + bytes.len();
    buffer[start..end].copy_from_slice(bytes);
    end
}

fn append_u64(buffer: &mut [u8], start: usize, value: u64) -> usize {
    if value == 0 {
        buffer[start] = b'0';
        return start + 1;
    }

    let mut digits = [0u8; 20];
    let mut remaining = value;
    let mut digit_count = 0usize;

    while remaining > 0 {
        digits[digit_count] = b'0' + (remaining % 10) as u8;
        digit_count += 1;
        remaining /= 10;
    }

    let end = start + digit_count;
    let mut target = start;
    while target < end {
        let source = digit_count - 1 - (target - start);
        buffer[target] = digits[source];
        target += 1;
    }

    end
}
