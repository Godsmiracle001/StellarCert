use soroban_sdk::{contract, contractimpl, Address, Env, String, Vec};

use crate::{
    DataKey, MultisigConfig, OptionalRequestStatus, PaginatedResult, Pagination, PendingRequest,
    RequestStatus, SignatureResult,
};

#[contract]
pub struct MultisigCertificateContract;

#[contractimpl]
impl MultisigCertificateContract {
    /// Initialize multisig configuration for an issuer
    pub fn init_multisig_config(
        env: Env,
        issuer: Address,
        threshold: u32,
        signers: Vec<Address>,
        max_signers: u32,
        admin: Address,
    ) {
        admin.require_auth();

        // Validate parameters
        #[allow(clippy::unnecessary_cast)]
        if threshold == 0
            || signers.is_empty()
            || threshold > signers.len() as u32
            || max_signers < threshold
        {
            panic!("Invalid multisig parameters");
        }

        // Check if already initialized
        if env
            .storage()
            .instance()
            .has(&DataKey::MultisigConfig(issuer.clone()))
        {
            panic!("Multisig config already exists for this issuer");
        }

        // Store configuration
        env.storage().instance().set(
            &DataKey::MultisigConfig(issuer.clone()),
            &MultisigConfig {
                threshold,
                signers,
                max_signers,
            },
        );

        // Store admin for this issuer
        env.storage()
            .instance()
            .set(&DataKey::IssuerAdmin(issuer), &admin);
    }

    /// Update multisig configuration
    pub fn update_multisig_config(
        env: Env,
        issuer: Address,
        new_threshold: Option<u32>,
        new_signers: Option<Vec<Address>>,
        new_max_signers: Option<u32>,
    ) {
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::IssuerAdmin(issuer.clone()))
            .expect("Issuer admin not found");
        admin.require_auth();

        let mut config: MultisigConfig = env
            .storage()
            .instance()
            .get(&DataKey::MultisigConfig(issuer.clone()))
            .expect("Multisig config not found");

        // Update configuration
        if let Some(signers) = new_signers {
            config.signers = signers;
        }
        if let Some(threshold) = new_threshold {
            config.threshold = threshold;
        }
        if let Some(max_signers) = new_max_signers {
            config.max_signers = max_signers;
        }

        // Validate updated configuration
        #[allow(clippy::unnecessary_cast)]
        if config.threshold == 0
            || config.signers.is_empty()
            || config.threshold > config.signers.len() as u32
            || config.max_signers < config.threshold
        {
            panic!("Invalid updated multisig parameters");
        }

        env.storage()
            .instance()
            .set(&DataKey::MultisigConfig(issuer), &config);
    }

    /// Get multisig configuration for an issuer
    pub fn get_multisig_config(env: Env, issuer: Address) -> MultisigConfig {
        env.storage()
            .instance()
            .get(&DataKey::MultisigConfig(issuer))
            .expect("Multisig config not found")
    }

    /// Propose a certificate for multisig approval
    pub fn propose_certificate(
        env: Env,
        request_id: String,
        issuer: Address,
        recipient: Address,
        metadata: String,
        expiration_days: u32,
    ) -> PendingRequest {
        // Check if issuer has multisig configuration
        if !env
            .storage()
            .instance()
            .has(&DataKey::MultisigConfig(issuer.clone()))
        {
            panic!("Issuer does not have multisig configuration");
        }

        // Check if request already exists
        if env
            .storage()
            .instance()
            .has(&DataKey::PendingRequest(request_id.clone()))
        {
            panic!("Request already exists");
        }

        let request = PendingRequest {
            id: request_id.clone(),
            issuer: issuer.clone(),
            recipient: recipient.clone(),
            metadata: metadata.clone(),
            proposer: issuer.clone(),
            approvals: Vec::new(&env),
            rejections: Vec::new(&env),
            created_at: env.ledger().timestamp(),
            expires_at: env.ledger().timestamp() + (expiration_days as u64 * 24 * 60 * 60), // Convert days to seconds
            status: RequestStatus::Pending,
        };

        env.storage()
            .instance()
            .set(&DataKey::PendingRequest(request_id.clone()), &request);
        track_pending_request_id(&env, &request_id);
        request
    }

    /// Approve a pending certificate request
    pub fn approve_request(env: Env, request_id: String, approver: Address) -> SignatureResult {
        approver.require_auth();

        let mut request: PendingRequest = env
            .storage()
            .instance()
            .get(&DataKey::PendingRequest(request_id.clone()))
            .expect("Request not found");

        // Check if request has expired
        if env.ledger().timestamp() > request.expires_at {
            request.status = RequestStatus::Expired;
            env.storage()
                .instance()
                .set(&DataKey::PendingRequest(request_id), &request);
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request has expired"),
                final_status: OptionalRequestStatus::Some(RequestStatus::Expired),
            };
        }

        // Check if request is still pending
        if request.status != RequestStatus::Pending {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request is not pending"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        // Get multisig configuration
        let config: MultisigConfig = env
            .storage()
            .instance()
            .get(&DataKey::MultisigConfig(request.issuer.clone()))
            .expect("Multisig config not found");

        // Check if approver is an authorized signer
        if !config.signers.contains(&approver) {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Approver is not an authorized signer"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        // Check if already approved
        if request.approvals.contains(&approver) {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request already approved by this signer"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        if request.rejections.contains(&approver) {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request already rejected by this signer"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        // Add approval
        request.approvals.push_back(approver);

        // Check if threshold is reached
        if request.approvals.len() >= config.threshold {
            request.status = RequestStatus::Approved;
        }

        env.storage()
            .instance()
            .set(&DataKey::PendingRequest(request_id), &request);

        SignatureResult {
            success: true,
            message: String::from_str(&env, "Approval recorded"),
            final_status: OptionalRequestStatus::Some(request.status),
        }
    }

    /// Reject a pending certificate request
    pub fn reject_request(
        env: Env,
        request_id: String,
        rejector: Address,
        _reason: Option<String>,
    ) -> SignatureResult {
        rejector.require_auth();

        let mut request: PendingRequest = env
            .storage()
            .instance()
            .get(&DataKey::PendingRequest(request_id.clone()))
            .expect("Request not found");

        // Check if request is still pending
        if request.status != RequestStatus::Pending {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request is not pending"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        // Get multisig configuration
        let config: MultisigConfig = env
            .storage()
            .instance()
            .get(&DataKey::MultisigConfig(request.issuer.clone()))
            .expect("Multisig config not found");

        // Check if rejector is an authorized signer
        if !config.signers.contains(&rejector) {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Rejector is not an authorized signer"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        // Check if already rejected
        if request.rejections.contains(&rejector) {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request already rejected by this signer"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        if request.approvals.contains(&rejector) {
            return SignatureResult {
                success: false,
                message: String::from_str(&env, "Request already approved by this signer"),
                final_status: OptionalRequestStatus::Some(request.status),
            };
        }

        // Add rejection
        request.rejections.push_back(rejector);

        // Check if threshold can still be reached
        let remaining_possible_approvals = config.signers.len() - request.rejections.len();
        if remaining_possible_approvals < config.threshold {
            request.status = RequestStatus::Rejected;
        }

        env.storage()
            .instance()
            .set(&DataKey::PendingRequest(request_id), &request);

        SignatureResult {
            success: true,
            message: String::from_str(&env, "Rejection recorded"),
            final_status: OptionalRequestStatus::Some(request.status),
        }
    }

    /// Issue an approved certificate
    pub fn issue_approved_certificate(env: Env, request_id: String) -> bool {
        let mut request: PendingRequest = env
            .storage()
            .instance()
            .get(&DataKey::PendingRequest(request_id.clone()))
            .expect("Request not found");

        if request.status != RequestStatus::Approved {
            return false;
        }

        // This would typically call the main certificate contract
        // For now, we just update the status
        request.status = RequestStatus::Issued;
        env.storage()
            .instance()
            .set(&DataKey::PendingRequest(request_id), &request);
        true
    }

    /// Get a pending request by ID
    pub fn get_pending_request(env: Env, request_id: String) -> PendingRequest {
        env.storage()
            .instance()
            .get(&DataKey::PendingRequest(request_id))
            .expect("Request not found")
    }

    /// Check if a request has expired
    pub fn is_expired(env: Env, request_id: String) -> bool {
        let request: PendingRequest = env
            .storage()
            .instance()
            .get(&DataKey::PendingRequest(request_id))
            .expect("Request not found");
        env.ledger().timestamp() > request.expires_at
    }

    /// Cancel a pending request (only proposer can cancel)
    pub fn cancel_request(env: Env, request_id: String, requester: Address) -> bool {
        requester.require_auth();

        let mut request: PendingRequest = env
            .storage()
            .instance()
            .get(&DataKey::PendingRequest(request_id.clone()))
            .expect("Request not found");

        if request.proposer != requester {
            panic!("Only proposer can cancel the request");
        }

        if request.status != RequestStatus::Pending {
            return false;
        }

        request.status = RequestStatus::Rejected;
        env.storage()
            .instance()
            .set(&DataKey::PendingRequest(request_id), &request);
        true
    }

    /// Get pending requests for an issuer (simplified pagination)
    pub fn get_pending_requests_for_issuer(
        env: Env,
        issuer: Address,
        pagination: Pagination,
    ) -> PaginatedResult {
        let request_ids = get_tracked_request_ids(&env);
        let mut filtered = Vec::<PendingRequest>::new(&env);

        for request_id in request_ids.iter() {
            if let Some(request) = env
                .storage()
                .instance()
                .get::<_, PendingRequest>(&DataKey::PendingRequest(request_id.clone()))
            {
                if request.status == RequestStatus::Pending && request.issuer == issuer {
                    filtered.push_back(request);
                }
            }
        }

        paginate_requests(&env, filtered, pagination)
    }

    /// Get pending requests for a signer (simplified pagination)
    pub fn get_pending_requests_for_signer(
        env: Env,
        signer: Address,
        pagination: Pagination,
    ) -> PaginatedResult {
        let request_ids = get_tracked_request_ids(&env);
        let mut filtered = Vec::<PendingRequest>::new(&env);

        for request_id in request_ids.iter() {
            if let Some(request) = env
                .storage()
                .instance()
                .get::<_, PendingRequest>(&DataKey::PendingRequest(request_id.clone()))
            {
                if request.status != RequestStatus::Pending {
                    continue;
                }

                let config = env
                    .storage()
                    .instance()
                    .get::<_, MultisigConfig>(&DataKey::MultisigConfig(request.issuer.clone()));

                if let Some(config) = config {
                    if config.signers.contains(&signer) {
                        filtered.push_back(request);
                    }
                }
            }
        }

        paginate_requests(&env, filtered, pagination)
    }
}

fn get_tracked_request_ids(env: &Env) -> Vec<String> {
    env.storage()
        .instance()
        .get(&DataKey::PendingRequestIds)
        .unwrap_or_else(|| Vec::new(env))
}

fn track_pending_request_id(env: &Env, request_id: &String) {
    let mut request_ids = get_tracked_request_ids(env);
    if !request_ids.contains(request_id) {
        request_ids.push_back(request_id.clone());
        env.storage()
            .instance()
            .set(&DataKey::PendingRequestIds, &request_ids);
    }
}

fn paginate_requests(
    env: &Env,
    requests: Vec<PendingRequest>,
    pagination: Pagination,
) -> PaginatedResult {
    let total = requests.len();
    let page = if pagination.page == 0 {
        1
    } else {
        pagination.page
    };
    let limit = pagination.limit;
    let mut data = Vec::new(env);

    if total == 0 || limit == 0 {
        return PaginatedResult {
            data,
            total,
            page,
            limit,
            has_next: false,
        };
    }

    let start = page.saturating_sub(1).saturating_mul(limit);
    if start >= total {
        return PaginatedResult {
            data,
            total,
            page,
            limit,
            has_next: false,
        };
    }

    let mut end = start.saturating_add(limit);
    if end > total {
        end = total;
    }

    let mut index = start;
    while index < end {
        if let Some(request) = requests.get(index) {
            data.push_back(request);
        }
        index += 1;
    }

    PaginatedResult {
        data,
        total,
        page,
        limit,
        has_next: end < total,
    }
}
