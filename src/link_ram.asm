; RAM-resident USB Link Cable state, descriptors, callbacks, and fast Z80 hooks.
; Included inside program_start..program_end (.assume adl=1).

; Wire protocol constants ("TBL1", 16-byte fixed frames)
LINK_PKT_SIZE       = 16
LINK_PKT_HELLO      = 1
LINK_PKT_SLAVE_RDY  = 2
LINK_PKT_MASTER_REQ = 3
LINK_PKT_SLAVE_RSP  = 4
LINK_PKT_PING       = 5
LINK_PKT_BYE        = 6
LINK_PKT_SLAVE_CAN  = 7

; Link status codes
LINK_STAT_DISC      = 0
LINK_STAT_WAITING   = 1
LINK_STAT_PC_DEV    = 2
LINK_STAT_HOST      = 3
LINK_STAT_LOST      = 4
LINK_STAT_BK_ERR    = 5

; Role modes
LINK_ROLE_NONE      = 0
LINK_ROLE_DEVICE    = 1
LINK_ROLE_HOST      = 2

; USB constants
USB_ROLE_DEVICE_BIT = 4
USB_ROLE_DEVICE_MASK = 1 << USB_ROLE_DEVICE_BIT
USB_SKIP_DISABLED   = $01
USB_SKIP_HUBS       = $08
USB_AUTO_TERMINATE  = $01
USB_SUCCESS_CODE    = 0
USB_IGNORE_CODE     = 1

USB_ROLE_CHANGED_EV = 0
USB_DEV_DISC_EV     = 1
USB_DEV_CONN_EV     = 2
USB_DEV_DIS_EV      = 3
USB_DEV_ENA_EV      = 4
USB_DEF_SETUP_EV    = 11
USB_HOST_CFG_EV     = 12

LINK_HOST_IDLE       = 0
LINK_HOST_READ_CFG   = 1
LINK_HOST_CONFIGURE  = 2
LINK_HOST_HANDSHAKE  = 3
LINK_HOST_SET_CFG    = 4
LINK_HOST_WRONG_PEER = 5
LINK_HOST_FAILED     = 6

;-------------------------------------------------------------------------------
; Mutable link state (must reside in RAM)
;-------------------------------------------------------------------------------
link_state_start:
link_usb_loaded:        .db 0
link_usb_inited:        .db 0
; Survives link_reset_session_ram until TI-OS has its hardware settings back.
link_usb_os_reattach:   .db 0
link_os_usb_otg_mask:   .dw 0
link_os_usb_int_route:  .db 0
link_os_usb_global_mask: .db 0
link_os_usb_control_mask: .db 0
link_os_usb_rx_mask:    .db 0
link_os_usb_tx_mask:    .db 0
link_os_usb_device_mask: .dw 0
link_active:            .db 0
link_status:            .db 0
link_role_mode:         .db 0
link_probe_listener:    .db 0
link_probe_reply_ttl:   .db 0
link_byte_failed:       .db 0
link_request_arm:       .db 0
link_request_byte:      .db 0
link_request_tries:     .db 0
link_reply_valid:       .db 0
link_reply_sequence:    .db 0
link_reply_arm:         .db 0
link_reply_input:       .db 0
link_reply_byte:        .db 0
link_usb_configured:    .db 0
link_host_handshake:    .db 0
link_peer_ready:        .db 0
link_peer_slave_armed:  .db 0
link_peer_slave_sb:     .db $FF
link_peer_slave_seq:    .db 0
link_peer_serial_ttl:   .db 0
link_slave_armed:       .db 0
link_slave_sb:          .db $FF
link_slave_seq:         .db 0
link_tx_seq:            .db 0
link_master_waiting:    .db 0
link_master_got_rsp:    .db 0
link_master_rsp_sb:     .db $FF
link_master_expected_seq: .db 0
link_tx_busy:           .db 0
link_rx_busy:           .db 0
link_tx_pending:        .db 0
link_usb_pumping:       .db 0
link_pending_op:        .db 0   ; 0=none, 1=Backup+Connect, 2=RestoreBackup
link_backup_verified:   .db 0
link_backup_present:    .db 0
link_unexpected_disc:   .db 0
link_disc_msg_pending:  .db 0
link_ui_dirty:          .db 0
link_keepalive_div:     .db 0
link_host_cfg_state:    .db 0
link_usb_is_host:       .db 0
link_usb_ram_base:      .dl 0
link_usb_ram_size:      .dl 0
link_usb_dev:           .dl 0
link_ep_tx:             .dl 0
link_ep_rx:             .dl 0
link_ep_ctrl:           .dl 0
link_err_msg_ptr:       .dl 0

link_tx_buf:            .block LINK_PKT_SIZE
link_tx_q:              .block LINK_PKT_SIZE
link_rx_buf:            .block 64
link_ctrl_setup:        .block 8
link_ctrl_buf:          .block 64
link_state_end:

;-------------------------------------------------------------------------------
; USBDRVCE relocated jump table (17 entries x 4 bytes)
;-------------------------------------------------------------------------------
link_usb_vecs:
usb_Init_vec:               jp 0
usb_Cleanup_vec:            jp 0
usb_PollTransfers_vec:      jp 0
usb_HandleEvents_vec:       jp 0
usb_FindDevice_vec:         jp 0
usb_ResetDevice_vec:        jp 0
usb_GetDeviceAddress_vec:   jp 0
usb_GetCfgTotalLen_vec:     jp 0
usb_GetDescriptor_vec:      jp 0
usb_GetStringDesc_vec:      jp 0
usb_SetConfiguration_vec:   jp 0
usb_GetDeviceEndpoint_vec:  jp 0
usb_SetEndpointFlags_vec:   jp 0
usb_GetRole_vec:            jp 0
usb_SchedCtrlXfer_vec:      jp 0
usb_ScheduleXfer_vec:       jp 0
usb_GetCounter_vec:         jp 0

;-------------------------------------------------------------------------------
; USB descriptors (must reside in RAM for EHCI/DMA access)
;-------------------------------------------------------------------------------
link_usb_dev_desc:
	.db 18, 1              ; bLength, USB_DEVICE_DESCRIPTOR
	.dw $0200              ; bcdUSB = 2.00
	.db $FF, 0, 0, 64      ; Vendor class/sub/proto, bMaxPacketSize0=64
	.dw $0451, $E008, $0100 ; VID=0451, PID=E008, bcdDevice=1.00
	.db 1, 2, 0, 1         ; iMfg=1, iProd=2, iSerial=0, bNumConfigurations=1

link_usb_cfg_desc:
	; Configuration Descriptor (9 bytes)
	.db 9, 2, 32, 0, 1, 1, 0, $80, 250
	; Interface Descriptor (9 bytes)
	.db 9, 4, 0, 0, 2, $FF, 0, 0, 3
	; Endpoint 0x81 Bulk IN (7 bytes)
	.db 7, 5, $81, 2, 64, 0, 0
	; Endpoint 0x02 Bulk OUT (7 bytes)
	.db 7, 5, $02, 2, 64, 0, 0

link_usb_cfg_list:
	.dl link_usb_cfg_desc

link_usb_langids:
	.db 4, 3, $09, $04

link_usb_str1:
	.db 24, 3
	.dw 'T','I','-','B','o','y',' ','L','i','n','k'
link_usb_str2:
	.db 20, 3
	.dw 'T','I','B','o','y','L','i','n','k'
link_usb_str3:
	.db 22, 3
	.dw 'T','I','B','o','y','L','i','n','k','1'

link_usb_str_list:
	.dl link_usb_str1, link_usb_str2, link_usb_str3

; Matches usbdrvce.s standardDescriptors struct layout exactly
link_usb_std_desc:
	.dl link_usb_dev_desc
	.dl link_usb_cfg_list
	.dl link_usb_langids
	.db 3
	.dl link_usb_str_list

;-------------------------------------------------------------------------------
; Helper: Clear link session runtime state (preserves usb_ram_base/size/backup flags)
;-------------------------------------------------------------------------------
link_reset_session_ram:
	xor a
	ld (link_usb_inited),a
	ld (link_active),a
	ld (link_role_mode),a
	ld (link_probe_listener),a
	ld (link_probe_reply_ttl),a
	ld (link_reply_valid),a
	ld (link_usb_configured),a
	ld (link_host_handshake),a
	ld (link_peer_ready),a
	ld (link_peer_slave_armed),a
	ld (link_peer_serial_ttl),a
	ld (link_slave_armed),a
	ld (link_tx_seq),a
	ld (link_master_waiting),a
	ld (link_master_got_rsp),a
	ld (link_tx_busy),a
	ld (link_rx_busy),a
	ld (link_tx_pending),a
	ld (link_usb_pumping),a
	ld (link_host_cfg_state),a
	ld (link_usb_is_host),a
	ld (link_keepalive_div),a
	dec a ; $FF
	ld (link_peer_slave_sb),a
	ld (link_slave_sb),a
	ld (link_master_rsp_sb),a
	or a
	sbc hl,hl
	ld (link_usb_dev),hl
	ld (link_ep_tx),hl
	ld (link_ep_rx),hl
	ld (link_ep_ctrl),hl
	ret

;-------------------------------------------------------------------------------
; Clear per-ROM link backup/error status when a new ROM starts
;-------------------------------------------------------------------------------
link_reset_rom_flags:
	xor a
	ld (link_byte_failed),a
	ld (link_backup_verified),a
	ld (link_backup_present),a
	ld (link_unexpected_disc),a
	ld (link_disc_msg_pending),a
	ld (link_status),a
	ret

;-------------------------------------------------------------------------------
; Sync Z80 SMC flags in z80codebase ($D4xxxx) from link_active
; Destroys: A, HL
;-------------------------------------------------------------------------------
link_sync_z80_hooks:
	ld a,(link_active)
	ld (z80codebase+link_z80_active_smc),a
	or a
	jr nz,_
	ld a,$FF
	ld (z80codebase+link_serial_rx_byte),a
_
	ret

;-------------------------------------------------------------------------------
; USB Event & Host Enum Callback Trampolines (logic resides in Flash link.asm)
;-------------------------------------------------------------------------------
link_usb_event_cb:
	AJUMP(LinkUsbEventHandler)

link_host_enum_cb:
	AJUMP(LinkHostEnumCb)

;-------------------------------------------------------------------------------
; Dummy EP0 control transfer callback (returns USB_SUCCESS)
;-------------------------------------------------------------------------------
link_ctrl_cb:
	xor a
	sbc hl,hl
	ret

;-------------------------------------------------------------------------------
; Queue & schedule TX packet
; Inputs: A=kind, B=seq, C=sb, E=sc (optional)
;-------------------------------------------------------------------------------
link_queue_pkt:
	push ix
	ld l,a
	ld a,(link_usb_configured)
	or a
	jr z,_lqp_done
	ld a,(link_tx_busy)
	or a
	jr nz,_lqp_defer
	ld a,(link_usb_pumping)
	or a
	jr nz,_lqp_defer
	ld ix,link_tx_buf
	call link_fill_pkt_buf
	call link_schedule_tx_now
	jr _lqp_done
_lqp_defer:
	; A keepalive must never replace a queued serial frame.
	ld a,l
	cp LINK_PKT_HELLO
	jr nz,_
	ld a,(link_tx_pending)
	or a
	jr nz,_lqp_done
_
	ld ix,link_tx_q
	call link_fill_pkt_buf
	ld a,1
	ld (link_tx_pending),a
_lqp_done:
	pop ix
	ret

link_fill_pkt_buf:
	ld (ix+0),'T'
	ld (ix+1),'B'
	ld (ix+2),'L'
	ld (ix+3),'1'
	ld (ix+4),l
	ld (ix+5),b
	ld (ix+6),c
	ld (ix+7),e
	xor a
	ld (ix+8),a \ ld (ix+9),a \ ld (ix+10),a \ ld (ix+11),a
	ld (ix+12),a \ ld (ix+13),a \ ld (ix+14),a \ ld (ix+15),a
	ld a,l
	cp LINK_PKT_MASTER_REQ
	jr nz,_lfpb_build
	ld a,(link_request_arm)
	ld (ix+8),a
	ret
_lfpb_build:
	cp LINK_PKT_SLAVE_RSP
	jr nz,_
	ld a,e
	cp $FE ; Replay: the listener is still armed
	ret nz
	ld a,(link_slave_seq)
	ld (ix+8),a
	ret
_
	cp LINK_PKT_HELLO
	ret nz
	ld (ix+8),12 ; Link protocol revision

	ret

link_schedule_tx_now:
	ld hl,(link_ep_tx)
	add hl,de
	or a
	sbc hl,de
	ret z
	ld a,1
	ld (link_tx_busy),a
	ld de,0
	push de
	ld de,link_tx_cb
	push de
	ld de,LINK_PKT_SIZE
	push de
	ld de,link_tx_buf
	push de
	push hl
	call usb_ScheduleXfer_vec
	ex de,hl
	ld hl,15
	add hl,sp
	ld sp,hl
	ex de,hl
	add hl,de
	or a
	sbc hl,de
	ret z
	xor a
	ld (link_tx_busy),a
	ret

link_tx_cb:
	xor a
	ld (link_tx_busy),a
	sbc hl,hl
	ret

;-------------------------------------------------------------------------------
; Schedule Bulk RX (64 bytes buffer on link_ep_rx)
;-------------------------------------------------------------------------------
link_schedule_rx:
	ld a,(link_usb_inited)
	or a
	ret z
	ld a,(link_usb_configured)
	or a
	ret z
	ld a,(link_rx_busy)
	or a
	ret nz
	ld hl,(link_ep_rx)
	add hl,de
	or a
	sbc hl,de
	ret z
	ld a,1
	ld (link_rx_busy),a
	ld de,0
	push de
	ld de,link_rx_cb
	push de
	ld de,64
	push de
	ld de,link_rx_buf
	push de
	push hl
	call usb_ScheduleXfer_vec
	ex de,hl
	ld hl,15
	add hl,sp
	ld sp,hl
	ex de,hl
	add hl,de
	or a
	sbc hl,de
	ret z
	xor a
	ld (link_rx_busy),a
	ret

;-------------------------------------------------------------------------------
; Bulk RX completion callback (CE ABI: sp+3=ep, sp+6=status, sp+9=len, sp+12=data)
;-------------------------------------------------------------------------------
link_rx_cb:
	push ix
	ld ix,0
	add ix,sp
	xor a
	ld (link_rx_busy),a
	ld a,(link_usb_inited)
	or a
	jr z,_rxcb_done
	ld a,(ix+9) ; usb_transfer_status_t
	or a ; USB_TRANSFER_COMPLETED == 0
	jr nz,_rxcb_done
	ld hl,(ix+12) ; transferred len
	ld de,LINK_PKT_SIZE
	or a
	sbc hl,de
	jr c,_rxcb_done
	call link_handle_rx_pkt
_rxcb_done:
	xor a
	sbc hl,hl
	pop ix
	ret

;-------------------------------------------------------------------------------
; Dispatch parsed 16-byte TBL1 packet in link_rx_buf
;-------------------------------------------------------------------------------
link_handle_rx_pkt:
	ld hl,link_rx_buf
	ld a,(hl) \ cp 'T' \ ret nz \ inc hl
	ld a,(hl) \ cp 'B' \ ret nz \ inc hl
	ld a,(hl) \ cp 'L' \ ret nz \ inc hl
	ld a,(hl) \ cp '1' \ ret nz \ inc hl
	; Any valid TBL1 packet confirms live peer
	ld a,(link_peer_ready)
	or a
	jr nz,_pkt_already_peer
	ld a,1
	ld (link_peer_ready),a
	ld (link_ui_dirty),a
_pkt_already_peer:
	ld a,(hl) ; kind (offset 4)
	inc hl
	ld b,(hl) ; seq (offset 5)
	inc hl
	ld c,(hl) ; sb (offset 6)

	cp LINK_PKT_HELLO
	jr nz,_pkt_not_hello
	ret

_pkt_not_hello:
	cp LINK_PKT_PING
	ret z

	cp LINK_PKT_BYE
	jr nz,_pkt_not_bye
	xor a
	ld (link_peer_ready),a
	ld (link_peer_slave_armed),a
	ld a,1
	ld (link_ui_dirty),a
	ret

_pkt_not_bye:
	cp LINK_PKT_SLAVE_RDY
	jr nz,_pkt_not_srdy
	ld a,1
	ld (link_peer_slave_armed),a
	ld a,b
	ld (link_peer_slave_seq),a
	ld a,c
	ld (link_peer_slave_sb),a
	ld a,120
	ld (link_peer_serial_ttl),a
	ret

_pkt_not_srdy:
	cp LINK_PKT_SLAVE_CAN
	jr nz,_pkt_not_scan
	xor a
	ld (link_peer_slave_armed),a
	ret

_pkt_not_scan:
	cp LINK_PKT_MASTER_REQ
	jp nz,_pkt_not_mreq
	ld a,(link_reply_valid)
	or a
	jr z,_pkt_new_request
	ld a,(link_reply_sequence)
	cp b
	jr nz,_pkt_new_request
	ld a,(link_reply_input)
	cp c
	jr nz,_pkt_new_request
	ld a,(link_rx_buf+8)
	ld hl,link_reply_arm
	cp (hl)
	jr nz,_pkt_new_request
	; The clock source retried a byte whose reply was lost. Reply
	; again without giving the Game Boy a second byte or interrupt.
	ld a,(link_reply_byte)
	jp _pkt_send_response
_pkt_new_request:
	ld a,(link_slave_armed)
	or a
	ret z
	; The request must target this arm. A delayed request must never
	; consume a later byte after the game cancels and starts a new transfer.
	ld a,(link_slave_seq)
	ld hl,link_rx_buf+8
	cp (hl)
	ret nz
	; Remember a genuine Crystal role exchange until the clock source
	; sends its first data byte. If it repeats $01, replay our $02 reply
	; without consuming the next guest byte or raising another interrupt.
	ld a,(link_probe_listener)
	or a
	jr z,_pkt_mreq_consume
	ld a,c
	cp $01
	jr nz,_pkt_probe_done
	ld a,(link_probe_reply_ttl)
	or a
	jr z,_pkt_probe_first
	ld a,(hram_base+$FFCB)
	cp $01
	jr z,_pkt_probe_replay
_pkt_probe_first:
	ld a,(hram_base+$FFCB)
	inc a
	jr nz,_pkt_mreq_consume
	ld a,(link_slave_sb)
	cp $02
	jr nz,_pkt_mreq_consume
	ld a,120
	ld (link_probe_reply_ttl),a
	jr _pkt_mreq_consume
_pkt_probe_done:
	xor a
	ld (link_probe_reply_ttl),a
	jr _pkt_mreq_consume

_pkt_probe_replay:
	ld c,$02
	ld e,$FE ; Keep the arm available and include it in this response
	ld a,LINK_PKT_SLAVE_RSP
	jp link_queue_pkt

_pkt_mreq_consume:
	ld a,1
	ld (link_reply_valid),a
	ld a,b
	ld (link_reply_sequence),a
	ld a,c
	ld (link_reply_input),a
	ld a,(link_slave_seq)
	ld (link_reply_arm),a
	ld a,(link_slave_sb)
	ld (link_reply_byte),a
	xor a
	ld (link_slave_armed),a
	; Write Master's SB byte to local GB SB, clear SC.7, raise Serial IF.3
	ld hl,z80codebase + (SB & $FFFF)
	ld (hl),c
	inc hl ; SC
	res 7,(hl)
	ld hl,z80codebase + active_ints
	set 3,(hl)
	; Disable slave polling checker until next SC write
	ld de,disabled_counter_checker
	ld hl,z80codebase + event_counter_checker_slot_serial
	ld (hl),e
	inc hl
	ld (hl),d
	; Reply with Slave's armed SB byte and Master's echoed seq (B unchanged!)
	ld a,(link_slave_sb)
_pkt_send_response:
	ld c,a
	ld e,$7E
	ld a,LINK_PKT_SLAVE_RSP
	jp link_queue_pkt

_pkt_not_mreq:
	cp LINK_PKT_SLAVE_RSP
	ret nz
	ld a,120
	ld (link_peer_serial_ttl),a
	ld a,(link_master_waiting)
	or a
	ret z
	ld a,(link_master_expected_seq)
	cp b
	ret nz
	ld a,c
	ld (link_master_rsp_sb),a
	ld a,(link_rx_buf+7)
	cp $FE
	jr nz,_
	ld a,(link_rx_buf+8)
	ld (link_peer_slave_seq),a
	ld a,1
	ld (link_peer_slave_armed),a
_
	ld a,1
	ld (link_master_got_rsp),a
	ret

;-------------------------------------------------------------------------------
; Pump USB events, then arm bulk endpoints outside the library callbacks.
; Requeuing in a callback can keep the driver's error flush from ending.
; Requires MB=$D0, IY=flags, ADL=1.
; Destroys: AF, BC, DE, HL
;-------------------------------------------------------------------------------
link_pump_usb:
	ld a,(link_usb_inited)
	or a
	ret z
#ifdef LINK_TRACE
	ld a,5
	call link_trace_stage
#endif
	call link_flush_tx_if_ready
	ld a,1
	ld (link_usb_pumping),a
#ifdef LINK_TRACE
	ld a,2
	call link_trace_stage
#endif
	call usb_HandleEvents_vec
#ifdef LINK_TRACE
	ld a,3
	call link_trace_stage
#endif
	call usb_PollTransfers_vec
	xor a
	ld (link_usb_pumping),a
#ifdef LINK_TRACE
	ld a,4
	call link_trace_stage
#endif
	call link_schedule_rx
#ifdef LINK_TRACE
	ld a,5
	call link_trace_stage
#endif
	jp link_flush_tx_if_ready

#ifdef LINK_TRACE
; Show the current operation as 1-7 white squares at the top of the link menu.
; Write to the active framebuffer directly so a stuck call cannot hide its mark.
; A = stage. Preserves all registers, including AF.
link_trace_stage:
	push af
	push bc
	push de
	push hl
	ld e,a
	ld a,(current_menu)
	cp LinkCableMenuIndex
	jr nz,_lts_done
	ld a,(menu_mode)
	cp 4
	jr nz,_lts_done
	ld hl,menu_frame_buffer+320*3+232
	ld b,7
_lts_row:
	push bc
	ld c,e
	ld b,7
_lts_square:
	ld a,c
	or a
	ld a,BLUE
	jr z,_lts_color
	dec c
	ld a,WHITE
_lts_color:
	push bc
	ld b,8
_lts_pixel:
	ld (hl),a
	inc hl
	djnz _lts_pixel
	pop bc
	inc hl
	inc hl
	djnz _lts_square
	ld bc,320-70
	add hl,bc
	pop bc
	djnz _lts_row
_lts_done:
	pop hl
	pop de
	pop bc
	pop af
	ret
#endif

link_flush_tx_if_ready:
	ld a,(link_tx_pending)
	or a
	ret z
	ld a,(link_tx_busy)
	or a
	ret nz
	ld a,(link_usb_configured)
	or a
	ret z
	xor a
	ld (link_tx_pending),a
	ld hl,link_tx_q
	ld de,link_tx_buf
	ld bc,LINK_PKT_SIZE
	ldir
	jp link_schedule_tx_now

;-------------------------------------------------------------------------------
; Z80 Hook 1: Called via CALL.IL from _writeSC when link_active != 0
; Input:  Z80 mode caller, (z80codebase+SC) already updated ($FF/$FE/$7E/$7F)
;         (z80codebase+SB) holds outgoing GB byte.
; Output: A = $FF (run internal Master serial timer)
;         A = $FE (Slave armed; serial_slave_checker installed)
;         A = 0   (serial disabled)
; Preserves ALL Z80 registers (BC, DE, HL, IX, IY, AF', BC', DE', HL') and MB=$D4!
;-------------------------------------------------------------------------------
link_z80_write_sc:
	push ix
	push iy
	push bc
	push de
	push hl
	ex af,af'
	exx
	push af
	push bc
	push de
	push hl
	exx
	ex af,af'

	ld a,$D0
	ld mb,a
	ld iy,flags

	; Crystal alternates between listener ($02) and clock source ($01)
	; until hSerialConnectionStatus changes from $FF. USB latency gives
	; both games time to cancel their receive windows before a clock arrives.
	; Keep the designated listener armed through that probe cycle only.
	ld a,(link_probe_listener)
	or a
	jr z,_lwsc_dispatch
	ld a,(hram_base+$FFCB) ; Crystal hSerialConnectionStatus
	inc a
	jr nz,_lwsc_dispatch
	ld a,(z80codebase+active_ints)
	bit 3,a
	jr nz,_lwsc_probe_done
	ld a,(link_slave_armed)
	or a
	jr z,_lwsc_dispatch
	ld a,(link_slave_sb)
	cp $02
	jr nz,_lwsc_dispatch
	ld a,(z80codebase + (SB & $FFFF))
	cp $01
	jr z,_lwsc_hold_arm
	cp $02
	jr nz,_lwsc_dispatch
_lwsc_hold_arm:
	; Keep the same advertised arm and its $02 response, even when
	; Crystal writes the next probe byte. A matched transfer ends the arm.
	ld a,$FE
	ld (z80codebase + (SC & $FFFF)),a
	call link_pump_usb
_lwsc_probe_done:
	ld a,$FE
	jp _lwsc_exit

_lwsc_dispatch:
	ld a,(z80codebase + (SC & $FFFF))
	cp $FF
	jp z,_lwsc_master
	cp $FE
	jr z,_lwsc_slave

	; Disabled / bit 7 == 0
	ld a,(link_slave_armed)
	or a
	jp z,_lwsc_ret_zero
	xor a
	ld (link_slave_armed),a
	ld a,LINK_PKT_SLAVE_CAN
	ld b,0
	ld c,$FF
	ld e,$7E
	call link_queue_pkt
	call link_pump_usb
_lwsc_ret_zero:
	xor a
	jp _lwsc_exit

_lwsc_slave:
	; Save outgoing SB and allocate sequence
	ld a,(z80codebase + (SB & $FFFF))
	ld (link_slave_sb),a
	ld a,(link_tx_seq)
	inc a
	ld (link_tx_seq),a
	ld (link_slave_seq),a
	ld b,a

	ld a,1
	ld (link_slave_armed),a
	ld a,(link_slave_sb)
	ld c,a
	ld a,(link_slave_seq)
	ld b,a
	ld e,$FE
	ld a,LINK_PKT_SLAVE_RDY
	call link_queue_pkt
	; Install serial_slave_checker into event_counter_checker_slot_serial
	ld de,serial_slave_checker
	ld hl,z80codebase + event_counter_checker_slot_serial
	ld (hl),e
	inc hl
	ld (hl),d
	call link_pump_usb
	ld a,$FE
	jp _lwsc_exit

_lwsc_master:
	; Cancel Slave if previously armed
	ld a,(link_slave_armed)
	or a
	jr z,_lwsc_master_send
	xor a
	ld (link_slave_armed),a
	ld a,LINK_PKT_SLAVE_CAN
	ld b,0
	ld c,$FF
	ld e,$7E
	call link_queue_pkt

_lwsc_master_send:
	call link_pump_usb
	ld a,(link_usb_configured)
	or a
	jp z,_lwsc_master_timeout
	ld a,(link_peer_slave_armed)
	or a
	jr nz,_lwsc_start_request
	; Keep polling across the frame boundary while Crystal is linked.
	; Returning $FF here would make the games consume different bytes.
	ld a,(hram_base+$FFCB)
	cp $02
	jp nz,_lwsc_master_unconnected
	call usb_GetCounter_vec
	push hl
_lwsc_ready_loop:
	call link_pump_usb
	ld a,(link_peer_slave_armed)
	or a
	jr nz,_lwsc_ready
	ld a,(link_usb_configured)
	or a
	jr z,_lwsc_not_ready
	call usb_GetCounter_vec
	pop de
	push de
	or a
	sbc hl,de
	ld de,93750 ; 500 ms to arm a data byte
	or a
	sbc hl,de
	jr c,_lwsc_ready_loop
_lwsc_not_ready:
	pop hl
	jp _lwsc_master_timeout
_lwsc_ready:
	pop hl

_lwsc_start_request:
	xor a
	ld (link_peer_slave_armed),a
	ld a,(link_peer_slave_seq)
	ld (link_request_arm),a
	ld a,(z80codebase + (SB & $FFFF))
	ld (link_request_byte),a
	ld a,(link_tx_seq)
	inc a
	ld (link_tx_seq),a
	ld (link_master_expected_seq),a
	ld a,3
	ld (link_request_tries),a
	xor a
	ld (link_master_got_rsp),a
	ld a,1
	ld (link_master_waiting),a
_lwsc_send_request:
	ld a,(link_master_expected_seq)
	ld b,a
	ld a,(link_request_byte)
	ld c,a
	ld e,$FF
	ld a,LINK_PKT_MASTER_REQ
	call link_queue_pkt

	call usb_GetCounter_vec
	push hl
_lwsc_wait_loop:
	call link_pump_usb
	ld a,(link_master_got_rsp)
	or a
	jr nz,_lwsc_wait_success
	ld a,(link_usb_configured)
	or a
	jr z,_lwsc_wait_failed
	call usb_GetCounter_vec
	pop de
	push de
	or a
	sbc hl,de
	ld de,18750 ; 100 ms before retrying the same byte
	or a
	sbc hl,de
	jr c,_lwsc_wait_loop
	pop hl
	ld hl,link_request_tries
	dec (hl)
	jr nz,_lwsc_send_request
	jr _lwsc_master_timeout
_lwsc_wait_success:
	pop hl
	xor a
	ld (link_master_waiting),a
	ld a,(link_master_rsp_sb)
	ld (z80codebase + link_serial_rx_byte),a
	ld a,$FF
	jr _lwsc_exit
_lwsc_wait_failed:
	pop hl
_lwsc_master_timeout:
	xor a
	ld (link_master_waiting),a
	ld a,(hram_base+$FFCB)
	cp $02
	jr nz,_lwsc_master_unconnected
	ld a,1
	ld (link_byte_failed),a
	ld a,z80codebase >> 16
	ld mb,a
	ld a,(ERROR_LINK_TIMEOUT << 2) + 5
	jp runtime_error_finish

_lwsc_master_unconnected:
	ld a,$FF
	ld (z80codebase + link_serial_rx_byte),a
_lwsc_exit:
	push af
	ld a,z80codebase >> 16
	ld mb,a
	pop af

	ex af,af'
	exx
	pop hl
	pop de
	pop bc
	pop af
	exx
	ex af,af'
	pop hl
	pop de
	pop bc
	pop iy
	pop ix
	ret.l

;-------------------------------------------------------------------------------
; Z80 Hook 2: Entered via JP.LIL while SPS points into the event dispatch table.
; Preserve the event context on SPL and jump back without using SPS.
;-------------------------------------------------------------------------------
link_z80_poll_slave:
	push af
	ld a,(link_usb_inited)
	or a
	jr z,_lzps_exit
	; Fast check: only run full USB handler if USB int bit active OR deferred TX pending
	ld a,(link_tx_pending)
	or a
	jr nz,_lzps_full
	ld a,(mpIntRawStatus+1)
	and $10 ; intUsb >> 8
	jr z,_lzps_exit
_lzps_full:
	push bc
	push de
	push hl
	push ix
	push iy
	ex af,af'
	exx
	push af
	push bc
	push de
	push hl
	exx
	ex af,af'
	ld a,$D0
	ld mb,a
	ld iy,flags
	call link_pump_usb
	ld a,z80codebase >> 16
	ld mb,a
	ex af,af'
	exx
	pop hl
	pop de
	pop bc
	pop af
	exx
	ex af,af'
	pop iy
	pop ix
	pop hl
	pop de
	pop bc
_lzps_exit:
	pop af
	jp.sis serial_slave_continue

;-------------------------------------------------------------------------------
; VBlank frame hook: called once per emulated frame from vblank_helper
; Runs in ADL=1 on myADLstack, MB=z80codebase>>16 on entry & return, IY saved by caller.
;-------------------------------------------------------------------------------
link_pump_frame:
	ld a,(link_disc_msg_pending)
	or a
	jr nz,_lpf_enter
	ld a,(link_usb_inited)
	or a
	ret z
_lpf_enter:
	push ix
	push iy
	push bc
	push de
	push hl
	ld a,$D0
	ld mb,a
	ld iy,flags

	; Decrement peer serial TTL cleanly
	ld hl,link_peer_serial_ttl
	ld a,(hl)
	or a
	jr z,_lpf_no_ttl
	dec (hl)
_lpf_no_ttl:
	ld hl,link_probe_reply_ttl
	ld a,(hl)
	or a
	jr z,_
	dec (hl)
_
	; Pump USB events
	call link_pump_usb

	; Keepalive HELLO every ~32 frames while configured
	ld a,(link_usb_configured)
	or a
	jr z,_lpf_chk_msg
	ld hl,link_keepalive_div
	inc (hl)
	ld a,(hl)
	and $1F
	jr nz,_lpf_chk_msg
	ld a,LINK_PKT_HELLO
	ld b,0
	ld c,0
	ld e,0
	call link_queue_pkt

_lpf_chk_msg:
	ld a,(link_disc_msg_pending)
	or a
	jr z,_lpf_done
	xor a
	ld (link_disc_msg_pending),a
	call link_sync_z80_hooks
	ld de,LinkLostOverlayMessage
	ACALL(SetEmulatorMessage)
_lpf_done:
	ld a,z80codebase >> 16
	ld mb,a
	pop hl
	pop de
	pop bc
	pop iy
	pop ix
	ret
