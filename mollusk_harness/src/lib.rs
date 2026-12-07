use {
    mollusk_svm::{Mollusk, MolluskContext, result::Check},
    pinocchio_associated_token_account_interface::instruction::{
        AccountLenHint, AssociatedTokenAccountInstruction, BumpSeedHint, CreateMode,
    },
    solana_account::Account,
    solana_instruction::{AccountMeta, Instruction},
    solana_program_error::ProgramError,
    solana_program_option::COption,
    solana_program_pack::Pack,
    solana_pubkey::Pubkey,
    solana_rent::Rent,
    solana_system_interface::program as system_program,
    spl_associated_token_account_interface::address::get_associated_token_address_with_program_id,
    spl_token_2022_interface::{
        extension::{BaseStateWithExtensions, ExtensionType, StateWithExtensions},
        state::{Account as Token2022Account, Mint as Token2022Mint},
    },
    spl_token_interface::state::{Account as TokenAccount, AccountState, Mint},
    std::{collections::HashMap, path::PathBuf, vec::Vec},
};

const PINOCCHIO_TOKEN_PROGRAM_NAME: &str = "pinocchio_token_program";
const SPL_TOKEN_2022_PROGRAM_NAME: &str = "spl_token_2022";

/// Select which ATA program implementation to load into the harness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AtaProgram {
    Legacy,
    Pinocchio,
}

fn ata_program_name(ata_program: AtaProgram) -> &'static str {
    match ata_program {
        AtaProgram::Legacy => "spl_associated_token_account",
        AtaProgram::Pinocchio => "pinocchio_associated_token_account_program",
    }
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../program/tests/fixtures")
        .join(format!("{name}.so"))
}

fn add_token_program_by_name(
    mollusk: &mut Mollusk,
    token_program_id: &Pubkey,
    token_program_name: &str,
) {
    match token_program_name {
        SPL_TOKEN_2022_PROGRAM_NAME | PINOCCHIO_TOKEN_PROGRAM_NAME => {
            let elf = mollusk_svm::file::read_file(fixture_path(token_program_name));
            mollusk.add_program_with_loader_and_elf(
                token_program_id,
                &mollusk_svm::program::loader_keys::LOADER_V3,
                &elf,
            );
        }
        // Custom test programs use Mollusk's normal name-based lookup
        _ => mollusk.add_program(token_program_id, token_program_name),
    }
}

/// The type of ATA creation instruction to build.
#[derive(Debug, Default)]
pub enum CreateAtaInstructionType {
    /// The standard `Create` instruction.
    #[default]
    Create,
    /// The `CreateIdempotent` instruction.
    CreateIdempotent,
    /// The p-ATA-only `CreateWithArgs` instruction.
    CreateWithArgs {
        mode: CreateMode,
        bump: Option<u8>,
        account_len: Option<u32>,
        rent_sysvar: bool,
    },
}

/// Calculate the expected account length for a Token-2022 account with `ImmutableOwner` extension
pub fn token_2022_immutable_owner_account_len() -> usize {
    ExtensionType::try_calculate_account_len::<Token2022Account>(&[ExtensionType::ImmutableOwner])
        .expect("Failed to calculate Token-2022 account length")
}

/// Calculate the rent-exempt balance for a Token-2022 account with `ImmutableOwner` extension
pub fn token_2022_immutable_owner_rent_exempt_balance() -> u64 {
    Rent::default().minimum_balance(token_2022_immutable_owner_account_len())
}

/// Calculate the rent-exempt balance for a standard SPL token account
pub fn token_account_rent_exempt_balance() -> u64 {
    Rent::default().minimum_balance(TokenAccount::LEN)
}

/// Test harness for ATA testing scenarios
pub struct AtaTestHarness {
    pub ctx: MolluskContext<HashMap<Pubkey, Account>>,
    pub token_program_id: Pubkey,
    pub payer: Pubkey,
    pub wallet: Option<Pubkey>,
    pub mint: Option<Pubkey>,
    pub mint_authority: Option<Pubkey>,
    pub ata_address: Option<Pubkey>,
}

impl AtaTestHarness {
    /// Ensure an account exists in the context store with the given lamports.
    /// If the account does not exist, it will be created as a system account.
    /// However, this can be called on a non-system account (to be used for
    /// example when testing accidental nested owners).
    pub fn ensure_account_exists_with_lamports(&self, address: Pubkey, lamports: u64) {
        let mut store = self.ctx.account_store.borrow_mut();
        if let Some(existing) = store.get_mut(&address) {
            if existing.lamports < lamports {
                existing.lamports = lamports;
            }
        } else {
            store.insert(address, AccountBuilder::system_account(lamports));
        }
    }

    /// Ensure multiple accounts exist in the context store with the provided lamports
    pub fn ensure_accounts_with_lamports(&self, entries: &[(Pubkey, u64)]) {
        for (address, lamports) in entries.iter().copied() {
            self.ensure_account_exists_with_lamports(address, lamports);
        }
    }

    /// Internal: create the mint account owned by the token program with given space
    fn create_mint_account(&mut self, mint_account: Pubkey, space: usize, mint_program_id: Pubkey) {
        let mint_rent = Rent::default().minimum_balance(space);
        let create_mint_ix = solana_system_interface::instruction::create_account(
            &self.payer,
            &mint_account,
            mint_rent,
            space as u64,
            &mint_program_id,
        );

        self.ctx
            .process_and_validate_instruction(&create_mint_ix, &[Check::success()]);
    }

    /// Create a new test harness with the specified token program
    pub fn new(token_program_id: &Pubkey) -> Self {
        Self::new_with_ata_program(token_program_id, AtaProgram::Legacy)
    }

    /// Create a new test harness with the selected ATA program implementation
    pub fn new_with_ata_program(token_program_id: &Pubkey, ata_program: AtaProgram) -> Self {
        let mut mollusk = Mollusk::new(
            &spl_associated_token_account_interface::program::id(),
            ata_program_name(ata_program),
        );
        add_token_program_by_name(
            &mut mollusk,
            &spl_token_interface::id(),
            PINOCCHIO_TOKEN_PROGRAM_NAME,
        );
        add_token_program_by_name(
            &mut mollusk,
            &spl_token_2022_interface::id(),
            SPL_TOKEN_2022_PROGRAM_NAME,
        );
        Self::new_with_mollusk(token_program_id, mollusk)
    }

    /// Create a new test harness using a custom token program ELF name under the
    /// provided token program id.
    pub fn new_with_token_program_name(
        token_program_id: &Pubkey,
        token_program_name: &str,
    ) -> Self {
        let mut mollusk = Mollusk::new(
            &spl_associated_token_account_interface::program::id(),
            ata_program_name(AtaProgram::Legacy),
        );
        add_token_program_by_name(&mut mollusk, token_program_id, token_program_name);
        Self::new_with_mollusk(token_program_id, mollusk)
    }

    /// Create a new test harness from a pre-configured Mollusk instance.
    fn new_with_mollusk(token_program_id: &Pubkey, mollusk: Mollusk) -> Self {
        let payer = Pubkey::new_unique();
        let ctx = mollusk.with_context(HashMap::new());

        let harness = Self {
            ctx,
            token_program_id: *token_program_id,
            payer,
            wallet: None,
            mint: None,
            mint_authority: None,
            ata_address: None,
        };
        harness.ensure_account_exists_with_lamports(payer, 10_000_000_000);
        harness
    }

    /// Add a wallet with the specified lamports
    pub fn with_wallet(mut self, lamports: u64) -> Self {
        let wallet = Pubkey::new_unique();
        self.ensure_accounts_with_lamports(&[(wallet, lamports)]);
        self.wallet = Some(wallet);
        self
    }

    /// Add an additional wallet (e.g. for sender/receiver scenarios) - returns harness and the new wallet
    pub fn with_additional_wallet(self, lamports: u64) -> (Self, Pubkey) {
        let additional_wallet = Pubkey::new_unique();
        self.ensure_accounts_with_lamports(&[(additional_wallet, lamports)]);
        (self, additional_wallet)
    }

    /// Create and initialize a mint with the specified decimals
    pub fn with_mint(mut self, decimals: u8) -> Self {
        let [mint_authority, mint_account] = [Pubkey::new_unique(); 2];

        self.create_mint_account(mint_account, Mint::LEN, self.token_program_id);

        self.mint = Some(mint_account);
        self.mint_authority = Some(mint_authority);
        self.initialize_mint(decimals)
    }

    /// Insert a raw mint account owned by the provided program and use it as the
    /// harness mint without attempting any mint initialization.
    pub fn with_raw_mint(mut self, owner: Pubkey, lamports: u64, data: Vec<u8>) -> Self {
        let mint = Pubkey::new_unique();
        self.ensure_account_exists_with_lamports(mint, lamports);
        {
            let mut store = self.ctx.account_store.borrow_mut();
            let mint_account = store.get_mut(&mint).expect("mint account must exist");
            mint_account.owner = owner;
            mint_account.data = data;
        }
        self.mint = Some(mint);
        self
    }

    /// Create and initialize a Token-2022 mint with specific extensions
    pub fn with_mint_with_extensions(mut self, extensions: &[ExtensionType]) -> Self {
        if self.token_program_id != spl_token_2022_interface::id() {
            panic!("with_mint_with_extensions() can only be used with Token-2022 program");
        }

        let [mint_authority, mint_account] = [Pubkey::new_unique(); 2];

        // Calculate space needed for extensions
        let space =
            ExtensionType::try_calculate_account_len::<spl_token_2022_interface::state::Mint>(
                extensions,
            )
            .expect("Failed to calculate mint space with extensions");

        self.create_mint_account(mint_account, space, spl_token_2022_interface::id());

        self.mint = Some(mint_account);
        self.mint_authority = Some(mint_authority);
        self
    }

    /// Initialize transfer fee extension on the current mint (requires Token-2022 mint with `TransferFeeConfig` extension)
    pub fn initialize_transfer_fee(self, transfer_fee_basis_points: u16, maximum_fee: u64) -> Self {
        let mint = self.mint.expect("Mint must be set");
        let mint_authority = self.mint_authority.expect("Mint authority must be set");

        let init_fee_ix = spl_token_2022_interface::extension::transfer_fee::instruction::initialize_transfer_fee_config(
            &spl_token_2022_interface::id(),
            &mint,
            Some(&mint_authority),
            Some(&mint_authority),
            transfer_fee_basis_points,
            maximum_fee,
        )
        .expect("Failed to create initialize_transfer_fee_config instruction");

        self.ctx
            .process_and_validate_instruction(&init_fee_ix, &[Check::success()]);
        self
    }

    /// Initialize mint (must be called after extensions are initialized)
    pub fn initialize_mint(self, decimals: u8) -> Self {
        let mint = self.mint.expect("Mint must be set");
        let mint_authority = self.mint_authority.expect("Mint authority must be set");

        let init_mint_ix = spl_token_2022_interface::instruction::initialize_mint(
            &self.token_program_id,
            &mint,
            &mint_authority,
            Some(&mint_authority),
            decimals,
        )
        .expect("Failed to create initialize_mint instruction");

        self.ctx
            .process_and_validate_instruction(&init_mint_ix, &[Check::success()]);
        self
    }

    /// Create an ATA for the wallet and mint (requires wallet and mint to be set)
    pub fn with_ata(mut self) -> Self {
        let wallet = self.wallet.expect("Wallet must be set before creating ATA");
        let mint = self.mint.expect("Mint must be set before creating ATA");

        let ata_address =
            get_associated_token_address_with_program_id(&wallet, &mint, &self.token_program_id);

        let instruction = build_create_ata_instruction(
            spl_associated_token_account_interface::program::id(),
            self.payer,
            ata_address,
            wallet,
            mint,
            self.token_program_id,
            CreateAtaInstructionType::default(),
        );

        self.ctx
            .process_and_validate_instruction(&instruction, &[Check::success()]);

        self.ata_address = Some(ata_address);
        self
    }

    /// Get a reference to an account by pubkey
    pub fn get_account(&self, pubkey: Pubkey) -> Account {
        self.ctx
            .account_store
            .borrow()
            .get(&pubkey)
            .expect("account not found")
            .clone()
    }

    /// Mint tokens to the ATA (requires `mint`, `mint_authority` and `ata_address` to be set)
    pub fn mint_tokens(&mut self, amount: u64) {
        let ata_address = self.ata_address.expect("ATA must be set");
        self.mint_tokens_to(ata_address, amount);
    }

    /// Mint tokens to a specific address
    pub fn mint_tokens_to(&mut self, destination: Pubkey, amount: u64) {
        let mint = self.mint.expect("Mint must be set");
        let mint_authority = self.mint_authority.expect("Mint authority must be set");
        self.mint_tokens_to_with_token_program(
            mint,
            mint_authority,
            destination,
            self.token_program_id,
            amount,
        );
    }

    /// Mint tokens to a specific address using an arbitrary token program
    pub fn mint_tokens_to_with_token_program(
        &mut self,
        mint: Pubkey,
        mint_authority: Pubkey,
        destination: Pubkey,
        token_program_id: Pubkey,
        amount: u64,
    ) {
        let mint_to_ix = spl_token_2022_interface::instruction::mint_to(
            &token_program_id,
            &mint,
            &destination,
            &mint_authority,
            &[],
            amount,
        )
        .unwrap();

        self.ctx
            .process_and_validate_instruction(&mint_to_ix, &[Check::success()]);
    }

    /// Create and initialize a mint under an arbitrary token program
    pub fn create_mint_with_token_program(
        &mut self,
        token_program_id: Pubkey,
        decimals: u8,
    ) -> (Pubkey, Pubkey) {
        let mint = Pubkey::new_unique();
        let mint_authority = Pubkey::new_unique();

        self.create_mint_account(mint, Mint::LEN, token_program_id);

        let initialize_mint_ix = spl_token_2022_interface::instruction::initialize_mint(
            &token_program_id,
            &mint,
            &mint_authority,
            Some(&mint_authority),
            decimals,
        )
        .expect("initialize mint instruction");
        self.ctx
            .process_and_validate_instruction(&initialize_mint_ix, &[Check::success()]);

        (mint, mint_authority)
    }

    /// Create an ATA for any owner and mint using an arbitrary token program
    pub fn create_ata_for_owner_with_token_program(
        &mut self,
        owner: Pubkey,
        owner_lamports: u64,
        mint: Pubkey,
        token_program_id: Pubkey,
    ) -> Pubkey {
        self.ensure_accounts_with_lamports(&[(owner, owner_lamports)]);

        let ata_address =
            get_associated_token_address_with_program_id(&owner, &mint, &token_program_id);

        let instruction = build_create_ata_instruction(
            spl_associated_token_account_interface::program::id(),
            self.payer,
            ata_address,
            owner,
            mint,
            token_program_id,
            CreateAtaInstructionType::default(),
        );

        self.ctx
            .process_and_validate_instruction(&instruction, &[Check::success()]);

        ata_address
    }

    /// Build a create ATA instruction for the current wallet and mint
    pub fn build_create_ata_instruction(
        &mut self,
        instruction_type: CreateAtaInstructionType,
    ) -> solana_instruction::Instruction {
        let wallet = self.wallet.expect("Wallet must be set");
        let mint = self.mint.expect("Mint must be set");
        let ata_address =
            get_associated_token_address_with_program_id(&wallet, &mint, &self.token_program_id);

        self.ata_address = Some(ata_address);

        build_create_ata_instruction(
            spl_associated_token_account_interface::program::id(),
            self.payer,
            ata_address,
            wallet,
            mint,
            self.token_program_id,
            instruction_type,
        )
    }

    /// Create an ATA for any owner. Ensure the owner exists as a system account,
    /// creating it with the given lamports if it does not exist.
    pub fn create_ata_for_owner(&mut self, owner: Pubkey, owner_lamports: u64) -> Pubkey {
        let mint = self.mint.expect("Mint must be set");
        self.create_ata_for_owner_with_token_program(
            owner,
            owner_lamports,
            mint,
            self.token_program_id,
        )
    }

    /// Build a `recover_nested` instruction and ensure all required accounts exist
    pub fn build_recover_nested_instruction(
        &mut self,
        owner_mint: Pubkey,
        nested_mint: Pubkey,
    ) -> solana_instruction::Instruction {
        let wallet = self.wallet.as_ref().expect("Wallet must be set");
        build_recover_nested_instruction(
            wallet,
            &owner_mint,
            &nested_mint,
            &self.token_program_id,
            &self.token_program_id,
            &[],
        )
    }

    /// Add a wallet and mint (convenience method)
    pub fn with_wallet_and_mint(self, wallet_lamports: u64, decimals: u8) -> Self {
        self.with_wallet(wallet_lamports).with_mint(decimals)
    }

    fn expected_ata_len(&self, mint: Pubkey) -> usize {
        if self.token_program_id != spl_token_2022_interface::id() {
            return TokenAccount::LEN;
        }
        let account = self.get_account(mint);
        let state = StateWithExtensions::<Token2022Mint>::unpack(&account.data)
            .expect("Failed to unpack Token-2022 mint fixture");
        let mint_extensions = state.get_extension_types().expect("Invalid mint extensions");
        let mut required = ExtensionType::get_required_init_account_extensions(&mint_extensions);
        if !required.contains(&ExtensionType::ImmutableOwner) {
            required.push(ExtensionType::ImmutableOwner);
        }
        ExtensionType::try_calculate_account_len::<Token2022Account>(&required)
            .expect("Failed to calculate Token-2022 ATA length")
    }

    /// Build and execute a create ATA instruction
    pub fn create_ata(&mut self, instruction_type: CreateAtaInstructionType) -> Pubkey {
        let wallet = self.wallet.expect("Wallet must be set");
        let mint = self.mint.expect("Mint must be set");
        let ata_address =
            get_associated_token_address_with_program_id(&wallet, &mint, &self.token_program_id);

        let instruction = build_create_ata_instruction(
            spl_associated_token_account_interface::program::id(),
            self.payer,
            ata_address,
            wallet,
            mint,
            self.token_program_id,
            instruction_type,
        );

        let expected_len = self.expected_ata_len(mint);
        let expected_balance = Rent::default().minimum_balance(expected_len);

        self.ctx.process_and_validate_instruction(
            &instruction,
            &[
                Check::success(),
                Check::account(&ata_address)
                    .space(expected_len)
                    .owner(&self.token_program_id)
                    .lamports(expected_balance)
                    .build(),
            ],
        );

        self.ata_address = Some(ata_address);
        ata_address
    }

    /// Insert a token account directly at the canonical ATA address.
    pub fn insert_token_account_at_ata_address(&self, owner: Pubkey) -> Pubkey {
        let wallet = self.wallet.as_ref().expect("Wallet must be set");
        let mint = self.mint.expect("Mint must be set");

        self.insert_token_account_at_ata_address_for_token_program(
            *wallet,
            mint,
            owner,
            self.token_program_id,
        )
    }

    /// Insert a token account directly at the canonical ATA address for the
    /// specified token program.
    pub fn insert_token_account_at_ata_address_for_token_program(
        &self,
        wallet: Pubkey,
        mint: Pubkey,
        owner: Pubkey,
        token_program_id: Pubkey,
    ) -> Pubkey {
        self.ensure_accounts_with_lamports(&[(owner, 1_000_000)]);
        let ata_address =
            get_associated_token_address_with_program_id(&wallet, &mint, &token_program_id);
        // Create token account with wrong owner at the ATA address
        let token_account = AccountBuilder::token_account(&mint, &owner, 0, &token_program_id);
        self.ctx
            .account_store
            .borrow_mut()
            .insert(ata_address, token_account);
        ata_address
    }

    /// Insert a token account directly at the canonical ATA address for the
    /// specified token program.
    pub fn insert_mint_account_for_token_program(
        &self,
        mint_authority: Pubkey,
        decimals: u8,
        token_program_id: Pubkey,
    ) -> Pubkey {
        self.ensure_accounts_with_lamports(&[(mint_authority, 1_000_000)]);
        let mint_address = Pubkey::new_unique();
        let mint_account = AccountBuilder::mint_account_with_mint_authority(
            &mint_authority,
            decimals,
            &token_program_id,
        );
        self.ctx
            .account_store
            .borrow_mut()
            .insert(mint_address, mint_account);
        mint_address
    }

    /// Execute an instruction with a modified account address (for testing non-ATA addresses)
    pub fn execute_with_wrong_account_address(
        &self,
        wrong_account: Pubkey,
        expected_error: ProgramError,
    ) {
        let wallet = self.wallet.expect("Wallet must be set");
        let mint = self.mint.expect("Mint must be set");

        // Create a token account at the wrong address
        self.ctx.account_store.borrow_mut().insert(
            wrong_account,
            AccountBuilder::token_account(&mint, &wallet, 0, &self.token_program_id),
        );

        let mut instruction = build_create_ata_instruction(
            spl_associated_token_account_interface::program::id(),
            self.payer,
            get_associated_token_address_with_program_id(&wallet, &mint, &self.token_program_id),
            wallet,
            mint,
            self.token_program_id,
            CreateAtaInstructionType::CreateIdempotent,
        );

        // Replace the ATA address with the wrong account address
        instruction.accounts[1] = AccountMeta::new(wrong_account, false);

        self.ctx
            .process_and_validate_instruction(&instruction, &[Check::err(expected_error)]);
    }

    /// Create ATA instruction with custom modifications (for special cases like legacy empty data)
    pub fn create_and_check_ata_with_custom_instruction<F>(
        &mut self,
        instruction_type: CreateAtaInstructionType,
        modify_instruction: F,
    ) -> Pubkey
    where
        F: FnOnce(&mut solana_instruction::Instruction),
    {
        let wallet = self.wallet.expect("Wallet must be set");
        let mint = self.mint.expect("Mint must be set");
        let ata_address =
            get_associated_token_address_with_program_id(&wallet, &mint, &self.token_program_id);

        let mut instruction = build_create_ata_instruction(
            spl_associated_token_account_interface::program::id(),
            self.payer,
            ata_address,
            wallet,
            mint,
            self.token_program_id,
            instruction_type,
        );

        // Apply custom modification
        modify_instruction(&mut instruction);

        let expected_len = self.expected_ata_len(mint);
        let expected_balance = Rent::default().minimum_balance(expected_len);

        self.ctx.process_and_validate_instruction(
            &instruction,
            &[
                Check::success(),
                Check::account(&ata_address)
                    .space(expected_len)
                    .owner(&self.token_program_id)
                    .lamports(expected_balance)
                    .build(),
            ],
        );

        self.ata_address = Some(ata_address);
        ata_address
    }
}

/// Encodes the instruction data payload for ATA creation-related instructions.
pub fn encode_create_ata_instruction_data(instruction_type: &CreateAtaInstructionType) -> Vec<u8> {
    let instruction = match instruction_type {
        CreateAtaInstructionType::Create => AssociatedTokenAccountInstruction::Create,
        CreateAtaInstructionType::CreateIdempotent => {
            AssociatedTokenAccountInstruction::CreateIdempotent
        }
        CreateAtaInstructionType::CreateWithArgs {
            mode,
            bump,
            account_len,
            ..
        } => AssociatedTokenAccountInstruction::CreateWithArgs {
            mode: *mode,
            bump: bump
                .and_then(BumpSeedHint::new)
                .map(Into::into)
                .unwrap_or_default(),
            account_len: account_len
                .and_then(AccountLenHint::new)
                .map(Into::into)
                .unwrap_or_default(),
        },
    };

    wincode::serialize(&instruction).unwrap()
}

/// Build a create associated token account instruction with a given discriminator
pub fn build_create_ata_instruction(
    ata_program_id: Pubkey,
    payer: Pubkey,
    ata_address: Pubkey,
    wallet: Pubkey,
    mint: Pubkey,
    token_program: Pubkey,
    instruction_type: CreateAtaInstructionType,
) -> Instruction {
    let mut accounts = vec![
        AccountMeta::new(payer, true),
        AccountMeta::new(ata_address, false),
        AccountMeta::new_readonly(wallet, false),
        AccountMeta::new_readonly(mint, false),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new_readonly(token_program, false),
    ];
    if matches!(
        &instruction_type,
        CreateAtaInstructionType::CreateWithArgs {
            rent_sysvar: true,
            ..
        }
    ) {
        accounts.push(AccountMeta::new_readonly(
            solana_sdk_ids::sysvar::rent::id(),
            false,
        ));
    }

    Instruction {
        program_id: ata_program_id,
        accounts,
        data: encode_create_ata_instruction_data(&instruction_type),
    }
}

pub fn build_recover_nested_instruction(
    wallet: &Pubkey,
    owner_mint: &Pubkey,
    nested_mint: &Pubkey,
    owner_token_program_id: &Pubkey,
    nested_token_program_id: &Pubkey,
    multisig_signers: &[&Pubkey],
) -> Instruction {
    let owner_ata =
        get_associated_token_address_with_program_id(wallet, owner_mint, owner_token_program_id);
    let destination_ata =
        get_associated_token_address_with_program_id(wallet, nested_mint, nested_token_program_id);
    let nested_ata = get_associated_token_address_with_program_id(
        &owner_ata,
        nested_mint,
        nested_token_program_id,
    );

    let mut accounts = vec![
        AccountMeta::new(nested_ata, false),
        AccountMeta::new_readonly(*nested_mint, false),
        AccountMeta::new(destination_ata, false),
        AccountMeta::new_readonly(owner_ata, false),
        AccountMeta::new_readonly(*owner_mint, false),
        AccountMeta::new(*wallet, multisig_signers.is_empty()),
        AccountMeta::new_readonly(*owner_token_program_id, false),
    ];

    // The nested token program account is normally optional, but with
    // multisig accounts, to have a stable order, the nested account is added
    if owner_token_program_id != nested_token_program_id || !multisig_signers.is_empty() {
        accounts.push(AccountMeta::new_readonly(*nested_token_program_id, false));
    }

    accounts.extend(
        multisig_signers
            .iter()
            .map(|s| AccountMeta::new_readonly(**s, true)),
    );

    Instruction {
        program_id: spl_associated_token_account_interface::program::id(),
        accounts,
        data: wincode::serialize(&AssociatedTokenAccountInstruction::RecoverNested).unwrap(),
    }
}

pub struct AccountBuilder;

impl AccountBuilder {
    pub fn system_account(lamports: u64) -> Account {
        Account {
            lamports,
            data: Vec::new(),
            owner: solana_system_interface::program::id(),
            executable: false,
            rent_epoch: 0,
        }
    }

    pub fn token_account(
        mint: &Pubkey,
        owner: &Pubkey,
        amount: u64,
        token_program: &Pubkey,
    ) -> Account {
        Self::token_account_with_close_authority(mint, owner, amount, None, token_program)
    }

    pub fn token_account_with_close_authority(
        mint: &Pubkey,
        owner: &Pubkey,
        amount: u64,
        close_authority: Option<Pubkey>,
        token_program: &Pubkey,
    ) -> Account {
        let account_data = TokenAccount {
            mint: *mint,
            owner: *owner,
            amount,
            delegate: COption::None,
            state: AccountState::Initialized,
            is_native: COption::None,
            delegated_amount: 0,
            close_authority: close_authority.into(),
        };

        let mut account = if *token_program == spl_token_2022_interface::id() {
            mollusk_svm_programs_token::token2022::create_account_for_token_account(account_data)
        } else {
            mollusk_svm_programs_token::token::create_account_for_token_account(account_data)
        };
        // Ensure the account is owned by specified token program. This supports testing scenarios
        // where the account is created with a custom token program.
        account.owner = *token_program;
        account
    }

    pub fn mint_account_with_mint_authority(
        mint_authority: &Pubkey,
        decimals: u8,
        token_program: &Pubkey,
    ) -> Account {
        let account_data = Mint {
            decimals,
            freeze_authority: COption::None,
            mint_authority: COption::Some(*mint_authority),
            is_initialized: true,
            supply: 0,
        };

        let mut account = if *token_program == spl_token_2022_interface::id() {
            mollusk_svm_programs_token::token2022::create_account_for_mint(account_data)
        } else {
            mollusk_svm_programs_token::token::create_account_for_mint(account_data)
        };
        // Ensure the account is owned by specified token program. This supports testing scenarios
        // where the account is created with a custom token program.
        account.owner = *token_program;
        account
    }
}
