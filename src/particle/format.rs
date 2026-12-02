//! The KV3 formats a particle system may be stored in. Source 2 upgrades an older format's
//! definitions when it loads them; the readers apply the upgrades of the classes they read.

/// The `vpcf` format GUIDs in version order (`vpcf1` at index 0 through `vpcf66`), stored as
/// big-endian 128-bit integers matching the on-disk byte sequence.
const FORMATS: [u128; 66] = [
    0xe607_7dd4_2c07_cb49_9718_5bfd_8d6c_3d21, // vpcf1
    0x0e96_1b31_fb6e_cc4f_aa8f_a776_78d7_991a, // vpcf2
    0x3a30_c257_36e7_da44_9bc8_3afa_5eb5_511d, // vpcf3
    0x13ef_64b1_b7a1_614d_ba14_6ac2_56e7_4533, // vpcf4
    0xdc4b_5cca_a3fd_2d4c_aee4_7063_66f5_5ccf, // vpcf5
    0x506f_3548_8347_714f_a2ff_0d5d_cae1_321b, // vpcf6
    0x1505_d945_3935_f743_8cd1_5b3a_6812_2c99, // vpcf7
    0x617d_68e9_d022_7745_b3fd_dbb8_a7f4_915f, // vpcf8
    0xcf23_c728_d4e0_9c4f_adb8_76f9_c2d9_c81c, // vpcf9
    0x3d67_efb5_5004_b04f_a91b_baca_e686_4827, // vpcf10
    0x9153_2b4f_7415_1a4c_8d1b_944b_49b4_9766, // vpcf11
    0x5e4e_2ecf_e0e5_a94d_930b_a526_a912_36e2, // vpcf12
    0x8e5a_b310_eeb1_144f_87a6_a7b6_aae3_7699, // vpcf13
    0xc156_9a1d_b4ef_2347_bbd9_20c4_f1b6_dd3d, // vpcf14
    0x12be_6d74_7dc9_a247_a445_9f9c_eb7e_f8f6, // vpcf15
    0xba3c_1b26_c702_4f42_854b_c432_c6f0_18d1, // vpcf16
    0x6722_ff0f_122a_e742_b21f_07c3_5f9e_8856, // vpcf17
    0xffdb_2b4d_e755_2642_8cd7_fa1d_b818_3f43, // vpcf18
    0xd865_fcaa_5a7a_014e_bd8d_3ac1_1842_2503, // vpcf19
    0x445d_37b1_2b0e_604f_a9f5_e53c_3ea2_d49e, // vpcf20
    0xcc0e_157a_65d8_8f43_ad53_5963_fe1a_2720, // vpcf21
    0xd055_a53c_2633_194e_8913_9172_0a2c_7d76, // vpcf22
    0xcdef_6c63_5165_ad40_801c_6085_f7e6_7e27, // vpcf23
    0x1592_a2c9_77bb_b247_af5d_67eb_30ba_6578, // vpcf24
    0x8d2d_ca7b_143a_764a_bd41_f483_fdf7_8d50, // vpcf25
    0x5886_2826_1e41_144f_b698_2e1e_5d00_dec6, // vpcf26
    0x1f96_c336_a402_524c_bf8f_6e31_47d7_d142, // vpcf27
    0xbb66_e96f_c38d_4844_8c90_1df8_4428_fe06, // vpcf28
    0xe8be_8855_53d6_ae4a_8e53_8053_8449_9e91, // vpcf29
    0xb7fb_a6a9_f743_4a46_91f8_f5af_23ba_f612, // vpcf30
    0x81d1_3c59_d6a1_6f4c_9a8c_0534_e8d4_4db0, // vpcf31
    0x6cec_5c35_0b97_6e49_aec5_c533_552f_c06c, // vpcf32
    0xcac8_1f97_99ce_1841_9fc0_c14b_c750_e0b5, // vpcf33
    0x38f0_ab82_0932_ab41_be59_7fef_88b6_b0bb, // vpcf34
    0xcafc_5bec_9db8_9145_9ef4_c867_9487_d623, // vpcf35
    0x5791_5cd1_e010_bc47_9333_1ac8_1da0_7b8d, // vpcf36
    0xc4c8_a1f9_9b15_8647_b740_4d1a_118c_8f46, // vpcf37
    0x785b_ea9d_23e7_ec11_822b_f993_5729_6c51, // vpcf38
    0x0d70_8510_62bf_b64c_ab6a_0000_9d1d_9e07, // vpcf39
    0x7b9a_fbae_c1b1_8444_a09a_073d_f895_8f98, // vpcf40
    0xe11d_cd43_25a8_6b48_bf4e_01da_ef9a_76b1, // vpcf41
    0x38f6_9182_8f8c_ca45_b4de_6df5_0192_ddeb, // vpcf42
    0xde80_261e_d7b3_da45_bc7c_83e2_e2de_2d13, // vpcf43
    0x8d3f_4cba_659a_b541_a50b_cc0e_683f_e00f, // vpcf44
    0x23d6_c373_41a1_f24d_b548_41dd_786e_6300, // vpcf45
    0x9404_7c33_21c6_d745_9c55_8118_ccb0_7eab, // vpcf46
    0xd786_095a_775a_f644_a885_9791_9205_2ad1, // vpcf47
    0x40aa_97a9_212e_cb4e_b4d4_be5e_b27d_9c61, // vpcf48
    0x1779_7a74_8cc2_6049_ab63_b6c3_d27d_8051, // vpcf49
    0xd429_64da_6f16_ed47_8f47_45d5_c5f1_bd9f, // vpcf50
    0x00d5_036d_9824_4e45_b833_f654_e870_bb3d, // vpcf51
    0x78ac_8249_0351_174b_bc4c_93a7_200d_2297, // vpcf52
    0xa29a_f47c_eb3c_2d49_93f8_1ed0_31c9_1cca, // vpcf53
    0x9515_6b32_e845_0440_aa5a_3e08_655f_f51f, // vpcf54
    0x5033_7e40_fa0a_e943_9afe_d317_d3f5_6886, // vpcf55
    0x67ae_7df0_0b74_8947_a729_6ddf_fc9f_855e, // vpcf56
    0x2e13_754f_5d4f_3c49_958e_3bb4_3280_89ba, // vpcf57
    0x9ca3_ad9b_31a9_d042_abdd_e5c1_b13d_37a6, // vpcf58
    0xfa7b_f96c_a052_1a44_87f0_856f_b7aa_a129, // vpcf59
    0x66a3_92cd_0d0b_1148_a18d_f6d4_72d1_9709, // vpcf60
    0x1dce_d339_4294_0744_9b78_8317_145b_1732, // vpcf61
    0x0da9_35c1_52ef_fa47_a9b8_83a3_82a7_7471, // vpcf62
    0x9ea6_e6a6_d352_2745_8b9c_ff3b_b91a_ca3e, // vpcf63
    0x3434_5fc9_efdf_354a_9913_024b_eddb_416a, // vpcf64
    0xa906_e848_10c2_d84c_811a_38b5_ef63_b195, // vpcf65
    0xe41b_57dd_6e58_414f_8b2d_5bbc_969e_1c53, // vpcf66
];

/// KV3's generic format, which predates every `vpcf` one.
const GENERIC: u128 = 0x7c16_1274_e906_9846_aff2_e63e_b590_37e7;

/// The format number of GUID `guid`: 0 for the generic format, `u32::MAX` (current) for one this
/// crate does not know, which a newer game writes.
pub(super) fn format_number(guid: &[u8; 16]) -> u32 {
    let id = u128::from_be_bytes(*guid);
    if id == GENERIC {
        return 0;
    }
    FORMATS
        .iter()
        .position(|&known| known == id)
        .map_or(u32::MAX, |index| index as u32 + 1)
}
