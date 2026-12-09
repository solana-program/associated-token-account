//! Instruction creators for the program
#[cfg(feature = "borsh")]
use borsh::{BorshDeserialize, BorshSchema, BorshSerialize};
use {
    crate::{
        address::{
            get_associated_token_address_and_bump_seed,
            get_associated_token_address_with_program_id,
        },
        program::id,
    },
    solana_instruction::{AccountMeta, Instruction},
    solana_pubkey::Pubkey,
    solana_sdk_ids::{system_program, sysvar},
};

/// Instructions supported by the `AssociatedTokenAccount` program
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "borsh",
    derive(BorshDeserialize, BorshSerialize, BorshSchema)
)]
pub enum AssociatedTokenAccountInstruction {
    /// Creates an associated token account for the given wallet address and
    /// token mint Returns an error if the account exists.
    ///
    ///   0. `[writeable,signer]` Funding account (must be a system account)
    ///   1. `[writeable]` Associated token account address to be created
    ///   2. `[]` Wallet address for the new associated token account
    ///   3. `[]` The token mint for the new associated token account
    ///   4. `[]` System program
    ///   5. `[]` SPL Token program
    Create,
    /// Creates an associated token account for the given wallet address and
    /// token mint, if it doesn't already exist.  Returns an error if the
    /// account exists, but with a different owner.
    ///
    ///   0. `[writeable,signer]` Funding account (must be a system account)
    ///   1. `[writeable]` Associated token account address to be created
    ///   2. `[]` Wallet address for the new associated token account
    ///   3. `[]` The token mint for the new associated token account
    ///   4. `[]` System program
    ///   5. `[]` SPL Token program
    CreateIdempotent,
    /// Transfers from and closes a nested associated token account: an
    /// associated token account owned by an associated token account.
    ///
    /// The tokens are moved from the nested associated token account to the
    /// wallet's associated token account, and the nested account lamports are
    /// moved to the wallet.
    ///
    /// Note: Nested token accounts are an anti-pattern, and almost always
    /// created unintentionally, so this instruction should only be used to
    /// recover from errors.
    ///
    ///   * Single owner
    ///   0. `[writeable]` Nested associated token account, must be owned by `3`
    ///   1. `[]` Token mint for the nested associated token account
    ///   2. `[writeable]` Wallet's associated token account
    ///   3. `[]` Owner associated token account address, must be owned by `5`
    ///   4. `[]` Token mint for the owner associated token account
    ///   5. `[writeable, signer]` Wallet address for the owner associated token
    ///      account
    ///   6. `[]` Token program for the owner mint
    ///   7. `[]` Optional token program for the nested mint, if different from `6`
    ///
    ///   * Multisignature owner
    ///   0. `[writeable]` Nested associated token account, must be owned by `3`
    ///   1. `[]` Token mint for the nested associated token account
    ///   2. `[writeable]` Wallet's associated token account
    ///   3. `[]` Owner associated token account address, must be owned by `5`
    ///   4. `[]` Token mint for the owner associated token account
    ///   5. `[writeable]` Multisignature wallet address for the owner associated
    ///      token account
    ///   6. `[]` Token program for the owner mint
    ///   7. `[]` Token program for the nested mint
    ///   8. ..`8+M` `[signer]` M signer accounts
    RecoverNested,
    /// Creates an associated token account for the given wallet address and token mint, with
    /// configurable creation mode and optional compute-saving hints.
    ///
    ///   0. `[writeable,signer]` Funding account (must be a system account)
    ///   1. `[writeable]` Associated token account address to be created
    ///   2. `[]` Wallet address for the new associated token account
    ///   3. `[]` The token mint for the new associated token account
    ///   4. `[]` System program
    ///   5. `[]` SPL Token program
    ///   6. `[]` Optional rent sysvar
    CreateWithArgs {
        /// Whether to behave like `Create` or `CreateIdempotent`
        mode: CreateMode,
        /// Bump seed of the associated token account address, or `0` for no hint
        bump: u8,
        /// Token-2022 account data length hint (including `ImmutableOwner`), or `0` for no hint.
        /// Ignored for SPL Token.
        account_len: u32,
    },
}

/// Specifies how `CreateWithArgs` treats an existing associated token account
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "borsh",
    derive(BorshDeserialize, BorshSerialize, BorshSchema),
    borsh(use_discriminant = true)
)]
pub enum CreateMode {
    /// Fail if the account exists, like `Create`
    Always = 0,
    /// Succeed if the account already exists for the wallet and mint, like `CreateIdempotent`
    Idempotent = 1,
}

/// Arguments for [`create_associated_token_account_with_args`]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CreateArgs {
    mode: CreateMode,
    account_len: u32,
    include_rent_sysvar: bool,
}

impl CreateArgs {
    /// Creates arguments with the given creation mode, the rent sysvar account included, and no
    /// account-length hint.
    #[must_use]
    pub const fn new(mode: CreateMode) -> Self {
        Self {
            mode,
            account_len: 0,
            include_rent_sysvar: true,
        }
    }

    /// Sets the Token-2022 account data length hint (`0` is treated as no hint by the program).
    ///
    /// Ignored for SPL Token (which always allocates 165 bytes). For Token-2022, a non-zero value
    /// is used directly as the allocated size and must include `ImmutableOwner` (170 bytes for a
    /// base Token-2022 mint, plus any extensions required by the mint). Values smaller than
    /// required, equal to 355 bytes (multisig size), or above the account size limit fail, while
    /// other larger values charge rent for the extra bytes.
    #[must_use]
    pub const fn with_account_len(mut self, account_len: u32) -> Self {
        self.account_len = account_len;
        self
    }

    /// Omits the optional rent sysvar account so the program queries the rent sysvar directly
    /// instead of reading it from an account. Saves 32 bytes of transaction size when the rent
    /// sysvar is not already referenced in the transaction, at a small compute cost.
    #[must_use]
    pub const fn without_rent_sysvar(mut self) -> Self {
        self.include_rent_sysvar = false;
        self
    }
}

fn build_associated_token_account_instruction(
    funding_address: &Pubkey,
    wallet_address: &Pubkey,
    token_mint_address: &Pubkey,
    token_program_id: &Pubkey,
    instruction: u8,
) -> Instruction {
    let associated_account_address = get_associated_token_address_with_program_id(
        wallet_address,
        token_mint_address,
        token_program_id,
    );
    // safety check, assert if not a creation instruction, which is only 0 or 1
    assert!(instruction <= 1);
    Instruction {
        program_id: id(),
        accounts: vec![
            AccountMeta::new(*funding_address, true),
            AccountMeta::new(associated_account_address, false),
            AccountMeta::new_readonly(*wallet_address, false),
            AccountMeta::new_readonly(*token_mint_address, false),
            AccountMeta::new_readonly(system_program::id(), false),
            AccountMeta::new_readonly(*token_program_id, false),
        ],
        data: vec![instruction],
    }
}

/// Creates `Create` instruction
pub fn create_associated_token_account(
    funding_address: &Pubkey,
    wallet_address: &Pubkey,
    token_mint_address: &Pubkey,
    token_program_id: &Pubkey,
) -> Instruction {
    build_associated_token_account_instruction(
        funding_address,
        wallet_address,
        token_mint_address,
        token_program_id,
        0, // AssociatedTokenAccountInstruction::Create
    )
}

/// Creates `CreateIdempotent` instruction
pub fn create_associated_token_account_idempotent(
    funding_address: &Pubkey,
    wallet_address: &Pubkey,
    token_mint_address: &Pubkey,
    token_program_id: &Pubkey,
) -> Instruction {
    build_associated_token_account_instruction(
        funding_address,
        wallet_address,
        token_mint_address,
        token_program_id,
        1, // AssociatedTokenAccountInstruction::CreateIdempotent
    )
}

/// Creates a `CreateWithArgs` instruction.
///
/// Always includes the derived PDA bump seed hint, and includes the rent sysvar account by
/// default. Use [`CreateArgs`] to configure the creation mode, an optional Token-2022 account
/// length hint, or to omit the rent sysvar account.
pub fn create_associated_token_account_with_args(
    funding_address: &Pubkey,
    wallet_address: &Pubkey,
    token_mint_address: &Pubkey,
    token_program_id: &Pubkey,
    args: CreateArgs,
) -> Instruction {
    let discriminator = 3;
    let (associated_account_address, bump) = get_associated_token_address_and_bump_seed(
        wallet_address,
        token_mint_address,
        &id(),
        token_program_id,
    );
    let mut accounts = Vec::with_capacity(if args.include_rent_sysvar { 7 } else { 6 });
    accounts.extend_from_slice(&[
        AccountMeta::new(*funding_address, true),
        AccountMeta::new(associated_account_address, false),
        AccountMeta::new_readonly(*wallet_address, false),
        AccountMeta::new_readonly(*token_mint_address, false),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new_readonly(*token_program_id, false),
    ]);
    if args.include_rent_sysvar {
        accounts.push(AccountMeta::new_readonly(sysvar::rent::id(), false));
    }
    let [len0, len1, len2, len3] = args.account_len.to_le_bytes();
    Instruction {
        program_id: id(),
        accounts,
        data: vec![discriminator, args.mode as u8, bump, len0, len1, len2, len3],
    }
}

/// Creates a `RecoverNested` instruction.
///
/// For mints under different token programs, use [`recover_nested_with_token_programs`].
/// For a multisig wallet, use [`recover_nested_with_signers`] or
/// [`recover_nested_with_token_programs_and_signers`].
pub fn recover_nested(
    wallet_address: &Pubkey,
    owner_token_mint_address: &Pubkey,
    nested_token_mint_address: &Pubkey,
    token_program_id: &Pubkey,
) -> Instruction {
    recover_nested_with_token_programs_and_signers(
        wallet_address,
        owner_token_mint_address,
        nested_token_mint_address,
        token_program_id,
        token_program_id,
        &[],
    )
}

/// Creates a `RecoverNested` instruction for mints under different token programs.
///
/// When both token program IDs are equal, this produces the same instruction as
/// [`recover_nested`]. For a multisig wallet, use
/// [`recover_nested_with_token_programs_and_signers`].
pub fn recover_nested_with_token_programs(
    wallet_address: &Pubkey,
    owner_token_mint_address: &Pubkey,
    nested_token_mint_address: &Pubkey,
    owner_token_program_id: &Pubkey,
    nested_token_program_id: &Pubkey,
) -> Instruction {
    recover_nested_with_token_programs_and_signers(
        wallet_address,
        owner_token_mint_address,
        nested_token_mint_address,
        owner_token_program_id,
        nested_token_program_id,
        &[],
    )
}

/// Creates a `RecoverNested` instruction supporting a multisig wallet.
///
/// With an empty `signer_pubkeys`, the wallet signs and this produces the same instruction as
/// [`recover_nested`]. Otherwise the wallet is a multisig, and `signer_pubkeys` are the signers
/// that authorize it. For mints under different token programs, use
/// [`recover_nested_with_token_programs_and_signers`].
pub fn recover_nested_with_signers(
    wallet_address: &Pubkey,
    owner_token_mint_address: &Pubkey,
    nested_token_mint_address: &Pubkey,
    token_program_id: &Pubkey,
    signer_pubkeys: &[&Pubkey],
) -> Instruction {
    recover_nested_with_token_programs_and_signers(
        wallet_address,
        owner_token_mint_address,
        nested_token_mint_address,
        token_program_id,
        token_program_id,
        signer_pubkeys,
    )
}

/// Creates a `RecoverNested` instruction supporting mixed token programs and multisig wallets.
///
/// With an empty `signer_pubkeys`, the wallet signs. Otherwise the wallet is a multisig, and
/// `signer_pubkeys` are the signers that authorize it. With the same token program and no signers,
/// this produces the same instruction as [`recover_nested`].
pub fn recover_nested_with_token_programs_and_signers(
    wallet_address: &Pubkey,
    owner_token_mint_address: &Pubkey,
    nested_token_mint_address: &Pubkey,
    owner_token_program_id: &Pubkey,
    nested_token_program_id: &Pubkey,
    signer_pubkeys: &[&Pubkey],
) -> Instruction {
    let owner_associated_account_address = get_associated_token_address_with_program_id(
        wallet_address,
        owner_token_mint_address,
        owner_token_program_id,
    );
    let destination_associated_account_address = get_associated_token_address_with_program_id(
        wallet_address,
        nested_token_mint_address,
        nested_token_program_id,
    );
    let nested_associated_account_address = get_associated_token_address_with_program_id(
        &owner_associated_account_address, // ATA is wrongly used as a wallet_address
        nested_token_mint_address,
        nested_token_program_id,
    );

    let mut accounts = vec![
        AccountMeta::new(nested_associated_account_address, false),
        AccountMeta::new_readonly(*nested_token_mint_address, false),
        AccountMeta::new(destination_associated_account_address, false),
        AccountMeta::new_readonly(owner_associated_account_address, false),
        AccountMeta::new_readonly(*owner_token_mint_address, false),
        AccountMeta::new(*wallet_address, signer_pubkeys.is_empty()),
        AccountMeta::new_readonly(*owner_token_program_id, false),
    ];
    // The nested token program is optional when it matches the owner's, but a
    // multisig wallet needs it so the signers start at a fixed index
    if owner_token_program_id != nested_token_program_id || !signer_pubkeys.is_empty() {
        accounts.push(AccountMeta::new_readonly(*nested_token_program_id, false));
    }
    accounts.extend(
        signer_pubkeys
            .iter()
            .map(|signer_pubkey| AccountMeta::new_readonly(**signer_pubkey, true)),
    );

    Instruction {
        program_id: id(),
        accounts,
        data: vec![2], // AssociatedTokenAccountInstruction::RecoverNested
    }
}
