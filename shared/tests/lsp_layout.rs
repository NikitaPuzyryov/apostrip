use shared::{SharedBlock, LSP_SNAPSHOT_VALUES};

#[test]
fn snapshot_is_only_read_back_for_its_channel_layout() {
    let block = SharedBlock::default();
    block.init();
    assert_eq!(block.lsp_channels(), 0);

    let mut written = [0.0f32; LSP_SNAPSHOT_VALUES];
    written[17] = 1.5;
    assert!(block.write_lsp_ports(&written, 2));
    assert_eq!(block.lsp_channels(), 2);

    let mut read = [0.0f32; LSP_SNAPSHOT_VALUES];
    assert!(!block.read_lsp_ports(&mut read, 1));
    assert_eq!(read[17], 0.0);
    assert!(block.read_lsp_ports(&mut read, 2));
    assert_eq!(read[17], 1.5);

    // Republishing for the other layout replaces the tag and the values.
    let mut mono = [0.0f32; LSP_SNAPSHOT_VALUES];
    mono[3] = -0.25;
    assert!(block.write_lsp_ports(&mono, 1));
    assert_eq!(block.lsp_channels(), 1);
    assert!(!block.read_lsp_ports(&mut read, 2));
    assert!(block.read_lsp_ports(&mut read, 1));
    assert_eq!(read[3], -0.25);
    assert_eq!(read[17], 0.0);
}
