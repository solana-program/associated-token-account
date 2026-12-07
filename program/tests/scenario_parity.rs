//! Local, typed scenario fixtures for reproducing candidate ATA tests across
//! the legacy and Pinocchio implementations. Both program ELF fixtures are
//! required; no live RPC or arbitrary generated instruction is used.

use {
    solana_program_error::ProgramError,
    solana_pubkey::Pubkey,
    spl_associated_token_account_mollusk_harness::{
        AtaProgram, AtaTestHarness, CreateAtaInstructionType,
    },
};

#[derive(Clone, Copy, Debug)]
enum Scenario {
    CreateThenIdempotent,
    RejectWrongAddressThenCreate,
}

fn run_scenario(implementation: AtaProgram, token_program: Pubkey, scenario: Scenario) {
    let mut harness = AtaTestHarness::new_with_ata_program(&token_program, implementation)
        .with_wallet_and_mint(1_000_000, 6);

    match scenario {
        Scenario::CreateThenIdempotent => {
            let created = harness.create_ata(CreateAtaInstructionType::Create);
            let repeated = harness.create_ata(CreateAtaInstructionType::CreateIdempotent);
            assert_eq!(
                created, repeated,
                "{implementation:?} {token_program} {scenario:?}: canonical address changed"
            );
        }
        Scenario::RejectWrongAddressThenCreate => {
            let wrong_address = Pubkey::new_unique();
            harness.execute_with_wrong_account_address(wrong_address, ProgramError::InvalidSeeds);
            let created = harness.create_ata(CreateAtaInstructionType::CreateIdempotent);
            assert_ne!(
                wrong_address, created,
                "{implementation:?} {token_program} {scenario:?}: wrong address accepted"
            );
        }
    }
}

fn run_matrix(scenario: Scenario) {
    for implementation in [AtaProgram::Legacy, AtaProgram::Pinocchio] {
        for token_program in [spl_token_interface::id(), spl_token_2022_interface::id()] {
            eprintln!("running {implementation:?} {token_program} {scenario:?}");
            run_scenario(implementation, token_program, scenario);
        }
    }
}

#[test]
fn scenario_create_then_idempotent() {
    run_matrix(Scenario::CreateThenIdempotent);
}

#[test]
fn scenario_reject_wrong_address_then_create() {
    run_matrix(Scenario::RejectWrongAddressThenCreate);
}
