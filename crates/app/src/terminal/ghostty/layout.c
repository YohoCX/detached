#include <ghostty/vt.h>
#include <ghostty/vt/snapshot.h>
#include <stdbool.h>
#include <stddef.h>

#define L(T) sizeof(T), _Alignof(T)
#define O(T, f) offsetof(T, f)

const size_t *detached_ghostty_layout(size_t index) {
    static const size_t layouts[][11] = {
        { L(GhosttyColorRgb), O(GhosttyColorRgb, r), O(GhosttyColorRgb, g), O(GhosttyColorRgb, b) },
        { L(GhosttyString), O(GhosttyString, ptr), O(GhosttyString, len) },
        { L(GhosttyBuffer), O(GhosttyBuffer, ptr), O(GhosttyBuffer, cap), O(GhosttyBuffer, len) },
        { L(GhosttyPointCoordinate), O(GhosttyPointCoordinate, x), O(GhosttyPointCoordinate, y) },
        { L(GhosttyPointValue), O(GhosttyPointValue, coordinate) },
        { L(GhosttyPoint), O(GhosttyPoint, tag), O(GhosttyPoint, value) },
        { L(GhosttyGridRef), O(GhosttyGridRef, node), O(GhosttyGridRef, x), O(GhosttyGridRef, y) },
        { L(GhosttySelection), O(GhosttySelection, start), O(GhosttySelection, end),
          O(GhosttySelection, rectangle) },
        { L(GhosttyTerminalScrollViewportValue), O(GhosttyTerminalScrollViewportValue, delta) },
        { L(GhosttyTerminalScrollViewport), O(GhosttyTerminalScrollViewport, tag),
          O(GhosttyTerminalScrollViewport, value) },
        { L(GhosttyTerminalModeConfig), O(GhosttyTerminalModeConfig, mode),
          O(GhosttyTerminalModeConfig, value) },
        { L(GhosttyStyle), O(GhosttyStyle, fg_color), O(GhosttyStyle, flags), O(GhosttyStyle, reserved) },
        { L(GhosttyRenderStateCursor), O(GhosttyRenderStateCursor, size),
          O(GhosttyRenderStateCursor, viewport_has_value), O(GhosttyRenderStateCursor, viewport_x),
          O(GhosttyRenderStateCursor, viewport_y), O(GhosttyRenderStateCursor, wide_tail),
          O(GhosttyRenderStateCursor, visible), O(GhosttyRenderStateCursor, blinking),
          O(GhosttyRenderStateCursor, password_input), O(GhosttyRenderStateCursor, visual_style) },
        { L(GhosttyRenderStateRowSelection), O(GhosttyRenderStateRowSelection, size),
          O(GhosttyRenderStateRowSelection, start_x), O(GhosttyRenderStateRowSelection, end_x) },
        { L(GhosttyClipboardContent), O(GhosttyClipboardContent, mime), O(GhosttyClipboardContent, data) },
        { L(GhosttyClipboardWrite), O(GhosttyClipboardWrite, location), O(GhosttyClipboardWrite, contents),
          O(GhosttyClipboardWrite, contents_len), O(GhosttyClipboardWrite, name),
          O(GhosttyClipboardWrite, granted), O(GhosttyClipboardWrite, can_remember),
          O(GhosttyClipboardWrite, ctx), O(GhosttyClipboardWrite, reply) },
        { L(GhosttyClipboardWriteReply), O(GhosttyClipboardWriteReply, size),
          O(GhosttyClipboardWriteReply, result), O(GhosttyClipboardWriteReply, remember) },
        { L(GhosttySurfacePosition), O(GhosttySurfacePosition, x), O(GhosttySurfacePosition, y) },
        { L(GhosttySelectionGestureGeometry), O(GhosttySelectionGestureGeometry, columns),
          O(GhosttySelectionGestureGeometry, cell_width), O(GhosttySelectionGestureGeometry, padding_left),
          O(GhosttySelectionGestureGeometry, screen_height) },
        { L(GhosttyClipboardRead), O(GhosttyClipboardRead, location), O(GhosttyClipboardRead, mimes),
          O(GhosttyClipboardRead, mimes_len), O(GhosttyClipboardRead, list),
          O(GhosttyClipboardRead, name), O(GhosttyClipboardRead, granted),
          O(GhosttyClipboardRead, can_remember), O(GhosttyClipboardRead, ctx),
          O(GhosttyClipboardRead, reply) },
        { L(GhosttyClipboardReadReply), O(GhosttyClipboardReadReply, size),
          O(GhosttyClipboardReadReply, result), O(GhosttyClipboardReadReply, contents),
          O(GhosttyClipboardReadReply, contents_len), O(GhosttyClipboardReadReply, available),
          O(GhosttyClipboardReadReply, available_len), O(GhosttyClipboardReadReply, remember) },
        { L(GhosttyTerminalSemanticPrompt), O(GhosttyTerminalSemanticPrompt, kind),
          O(GhosttyTerminalSemanticPrompt, prompt_kind),
          O(GhosttyTerminalSemanticPrompt, has_exit_code),
          O(GhosttyTerminalSemanticPrompt, exit_code),
          O(GhosttyTerminalSemanticPrompt, command),
          O(GhosttyTerminalSemanticPrompt, error) },
        { L(GhosttyTerminalScrollbar), O(GhosttyTerminalScrollbar, total),
          O(GhosttyTerminalScrollbar, offset), O(GhosttyTerminalScrollbar, len) },
        { L(GhosttySelectionBuffer), O(GhosttySelectionBuffer, ptr),
          O(GhosttySelectionBuffer, cap), O(GhosttySelectionBuffer, len) },
    };
    return index < sizeof(layouts) / sizeof(layouts[0]) ? layouts[index] : NULL;
}

GhosttyResult detached_ghostty_restore(const uint8_t *bytes, size_t len,
                                      size_t continuation, GhosttyTerminal *terminal) {
    GhosttySnapshotDecoder decoder = NULL;
    GhosttyResult result = ghostty_snapshot_decoder_new_buf(NULL, &decoder, bytes, len);
    if (result != GHOSTTY_SUCCESS) return result;
    result = ghostty_snapshot_decoder_set(
        decoder, GHOSTTY_SNAPSHOT_DECODER_OPT_MAX_CONTINUATION_BYTES, &continuation);
    if (result == GHOSTTY_SUCCESS) result = ghostty_snapshot_decoder_decode(decoder, terminal);
    ghostty_snapshot_decoder_free(decoder);
    return result;
}

bool detached_ghostty_row_flags(const GhosttyGridRef *ref, bool *wrapped, bool *hyperlink) {
    GhosttyRow row = 0;
    if (ghostty_grid_ref_row(ref, &row) != GHOSTTY_SUCCESS) return false;
    bool w = false;
    bool h = false;
    if (ghostty_row_get(row, GHOSTTY_ROW_DATA_WRAP, &w) != GHOSTTY_SUCCESS) w = false;
    if (ghostty_row_get(row, GHOSTTY_ROW_DATA_HYPERLINK, &h) != GHOSTTY_SUCCESS) h = false;
    if (wrapped) *wrapped = w;
    if (hyperlink) *hyperlink = h;
    return true;
}

int detached_ghostty_cell_hyperlink_uri(const GhosttyGridRef *ref, uint8_t *buf, size_t cap,
                                        size_t *out_len) {
    GhosttyCell cell = 0;
    if (ghostty_grid_ref_cell(ref, &cell) != GHOSTTY_SUCCESS) return -1;
    bool has_link = false;
    if (ghostty_cell_get(cell, GHOSTTY_CELL_DATA_HAS_HYPERLINK, &has_link) != GHOSTTY_SUCCESS ||
        !has_link) {
        return -1;
    }
    GhosttyResult r = ghostty_grid_ref_hyperlink_uri(ref, buf, cap, out_len);
    if (r == GHOSTTY_SUCCESS) return 0;
    if (r == GHOSTTY_OUT_OF_SPACE) return 1;
    return -1;
}
