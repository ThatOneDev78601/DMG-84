; Archived Flash routines for USB Link Cable, UI menu integration, and verified save backups.
; Included inside arc_start (.assume adl=1).
; NOTE: Always use ACALL/AJUMP/APTR (or relative jr/djnz) when referencing code/data in arc_start.

; Scratch slots inside link_ctrl_buf (safe while USB is not running)
LINK_TMP_APPVAR  = link_ctrl_buf + 0
LINK_TMP_SIZE    = link_ctrl_buf + 3
LINK_TMP_ENDREL  = link_ctrl_buf + 6
LINK_TMP_ARCCODE = link_ctrl_buf + 9
LINK_TMP_LOADSZ  = link_ctrl_buf + 12
LINK_TMP_VECTBL  = link_ctrl_buf + 15
LINK_TMP_COMPTYP = link_ctrl_buf + 18
LINK_TMP_COMPLEN = link_ctrl_buf + 21
LINK_TMP_COMPSRC = link_ctrl_buf + 24

; Export indices into USBDRVCE.8xv vector table (matching usbdrvce.lib order)
LinkUsbExportIndices:
	.db 0   ; usb_Init
	.db 1   ; usb_Cleanup
	.db 2   ; usb_PollTransfers
	.db 3   ; usb_HandleEvents
	.db 12  ; usb_FindDevice
	.db 13  ; usb_ResetDevice
	.db 15  ; usb_GetDeviceAddress
	.db 17  ; usb_GetConfigurationDescriptorTotalLength
	.db 18  ; usb_GetDescriptor
	.db 20  ; usb_GetStringDescriptor
	.db 23  ; usb_SetConfiguration
	.db 28  ; usb_GetDeviceEndpoint
	.db 36  ; usb_SetEndpointFlags
	.db 38  ; usb_GetRole
	.db 42  ; usb_ScheduleControlTransfer
	.db 43  ; usb_ScheduleTransfer
	.db 46  ; usb_GetCounter
LINK_USB_EXPORT_COUNT = $ - LinkUsbExportIndices

LinkUSBDrvName:
	.db appVarObj,"USBDRVCE",0

;-------------------------------------------------------------------------------
; Store ArcBase-relative error offset into link_err_msg_ptr and set Carry.
; Input: DE = label offset in arc_start (e.g. LinkErrNoUSBDRV)
; Output: Carry SET, link_status = LINK_STAT_BK_ERR
;-------------------------------------------------------------------------------
LinkFailWithErr:
	ld (link_err_msg_ptr),de
	ld a,LINK_STAT_BK_ERR
	ld (link_status),a
	scf
	ret

;-------------------------------------------------------------------------------
; Build <ROM>Bk0 name in ROMName buffer (e.g. PokemBk0)
; Output: HL = ROMName
; Destroys: AF
;-------------------------------------------------------------------------------
GetLinkBackupFileName:
	ld hl,ROMName
	push hl
	 xor a
_glbfn_find_end:
	 inc hl
	 cp (hl)
	 jr nz,_glbfn_find_end
	 dec hl
	 ld (hl),'0'
	 dec hl
	 ld (hl),'k'
	 dec hl
	 ld (hl),'B'
	pop hl
	ret

;-------------------------------------------------------------------------------
; Build <ROM>SAV name in ROMName buffer (e.g. PokemSAV)
; Output: HL = ROMName
; Destroys: AF
;-------------------------------------------------------------------------------
GetLinkSAVFileName:
	ld hl,ROMName
	push hl
	 xor a
_glsfn_find_end:
	 inc hl
	 cp (hl)
	 jr nz,_glsfn_find_end
	 dec hl
	 ld (hl),'V'
	 dec hl
	 ld (hl),'A'
	 dec hl
	 ld (hl),'S'
	pop hl
	ret

;-------------------------------------------------------------------------------
; Locate, allocate, copy, relocate USBDRVCE.8xv and resolve vectors.
; Call BEFORE SetCustomHardwareSettings (with TI-OS settings & ArcBase valid).
; Callers MUST use ACALL_SAFERET because archiving USBDRVCE can trigger GC.
; Output: Carry CLEAR on success; Carry SET on failure (link_err_msg_ptr set).
;-------------------------------------------------------------------------------
LinkLoadUSBDRVCE:
	ld a,(link_usb_loaded)
	or a
	ret nz ; Carry clear

	APTR(LinkUSBDrvName)
	ACALL(LookUpAppvar)
	jr nc,_llusb_found
	ld de,LinkErrNoUSBDRV
	jr LinkFailWithErr

_llusb_found:
	jr nz,_llusb_in_arc
	; USBDRVCE is in RAM -> archive it first
	APTR(LinkUSBDrvName)
	call _Mov9ToOP1
	call Arc_Unarc_Safe
	jr nc,_llusb_recheck
	ld de,LinkErrUsbArc
	jr LinkFailWithErr
_llusb_recheck:
	APTR(LinkUSBDrvName)
	ACALL(LookUpAppvar)
	jr nc,_llusb_found2
	ld de,LinkErrNoUSBDRV
	jr LinkFailWithErr
_llusb_found2:
	jr nz,_llusb_in_arc
	ld de,LinkErrUsbArc
	AJUMP(LinkFailWithErr)

_llusb_in_arc:
	; HL = payload start ($C0 $C1 ...), BC = total payload size
	ld a,(hl)
	cp $C0
	jr nz,_llusb_bad
	inc hl
	ld a,(hl)
	cp $C1
	jr nz,_llusb_bad
	dec hl
	push hl
	 ld hl,128
	 or a
	 sbc hl,bc
	pop hl
	jr c,_llusb_hdr_ok
_llusb_bad:
	ld de,LinkErrBadUSBDRV
	AJUMP(LinkFailWithErr)

_llusb_hdr_ok:
	ld (LINK_TMP_APPVAR),hl
	ld (LINK_TMP_SIZE),bc
	inc hl \ inc hl \ inc hl ; skip $C0 $C1 version
	ld (LINK_TMP_VECTBL),hl

	ld hl,(LINK_TMP_APPVAR)
	ld bc,(LINK_TMP_SIZE)
	add hl,bc
	ld de,-6
	add hl,de
	ld (LINK_TMP_ENDREL),hl
	ld de,(hl) ; code_off
	inc hl \ inc hl \ inc hl
	ld bc,(hl) ; loaded_size
	ld (LINK_TMP_LOADSZ),bc

	ld hl,(LINK_TMP_APPVAR)
	add hl,de
	ld (LINK_TMP_ARCCODE),hl

	; Sanity check loaded_size <= 16384
	ld hl,16384
	or a
	sbc hl,bc
	jr c,_llusb_bad

	; Allocate loaded_size bytes at userMem + (asm_prgm_size)
	ld hl,(asm_prgm_size)
	ld de,userMem
	add hl,de
	ld de,(LINK_TMP_LOADSZ)
	ACALL(InsertMemSafe)
	jr nc,_llusb_alloc_ok
	ld de,LinkErrLowMem
	AJUMP(LinkFailWithErr)

_llusb_alloc_ok:
	; DE = newly inserted RAM block
	ld (link_usb_ram_base),de
	ld bc,(LINK_TMP_LOADSZ)
	ld (link_usb_ram_size),bc
	ld hl,(LINK_TMP_ARCCODE)
	ldir

	; Apply 2-byte relocations from reloc_tbl (= arc_code + loaded_size) to end_reloc
	ld hl,(LINK_TMP_ARCCODE)
	ld bc,(LINK_TMP_LOADSZ)
	add hl,bc
	ld bc,(link_usb_ram_base) ; BC = RAM base for relocation adjustment
_llusb_reloc_loop:
	ld de,(LINK_TMP_ENDREL)
	or a
	sbc hl,de
	jr z,_llusb_reloc_done
	add hl,de
	ld e,(hl)
	inc hl
	ld d,(hl)
	inc hl
	push hl ; save reloc_tbl ptr
	 ex.s de,hl
	 add hl,bc ; HL = ptr to 24-bit word inside relocated RAM block
	 push hl
	  ld hl,(hl)
	  add hl,bc
	  ex de,hl ; DE = adjusted 24-bit address
	 pop hl
	 ld (hl),de
	pop hl
	jr _llusb_reloc_loop

_llusb_reloc_done:
	; Resolve all 17 jump table entries in link_usb_vecs
	APTR(LinkUsbExportIndices)
	ld ix,link_usb_vecs
	ld b,LINK_USB_EXPORT_COUNT
	ld de,(link_usb_ram_base)
_llusb_vec_loop:
	push bc
	 ld a,(hl) ; export index
	 inc hl
	 push hl
	  or a
	  sbc hl,hl
	  ld l,a
	  add hl,hl ; idx * 2
	  ld bc,(LINK_TMP_VECTBL)
	  add hl,bc
	  inc.s bc ; zero top byte
	  ld c,(hl)
	  inc hl
	  ld b,(hl)
	  ld hl,(link_usb_ram_base)
	  add hl,bc
	  ld (ix+0),$C3 ; JP
	  ld (ix+1),hl
	  lea ix,ix+4
	 pop hl
	pop bc
	djnz _llusb_vec_loop

	ld a,1
	ld (link_usb_loaded),a
	or a
	ret

;-------------------------------------------------------------------------------
; Start USB stack while TI-OS hardware settings are active (before SetCustomHardwareSettings).
; Clears intTmr3 in mpIntEnable so usbdrvce's timer check stays disabled cleanly.
; Must have USBDRVCE already loaded via LinkLoadUSBDRVCE.
; Saves & restores caller MB/IY cleanly.
; Output: Carry CLEAR on success; Carry SET on error.
;-------------------------------------------------------------------------------
LinkStartUSB:
	ld a,(link_usb_loaded)
	or a
	jr nz,_lsu_loaded
	scf
	ret
_lsu_loaded:
	push iy
	ld a,mb
	push af
	ld a,$D0
	ld mb,a
	ld iy,flags

	; Ensure Timer 3 interrupt is masked before initializing USBDRVCE
	ld hl,mpIntEnable
	res 3,(hl)

	call link_reset_session_ram
	; Capture TI-OS interrupt routing before usb_Init replaces it.
	ld a,(LINK_USB_OTG_MASK)
	ld (link_os_usb_otg_mask),a
	ld a,(LINK_USB_OTG_MASK+1)
	ld (link_os_usb_otg_mask+1),a
	ld a,(LINK_USB_INT_ROUTE)
	ld (link_os_usb_int_route),a
	ld a,(LINK_USB_GLOBAL_MASK)
	ld (link_os_usb_global_mask),a
	ld a,(LINK_USB_CONTROL_MASK)
	ld (link_os_usb_control_mask),a
	ld a,(LINK_USB_RX_MASK)
	ld (link_os_usb_rx_mask),a
	ld a,(LINK_USB_TX_MASK)
	ld (link_os_usb_tx_mask),a
	ld a,(LINK_USB_DEVICE_MASK)
	ld (link_os_usb_device_mask),a
	ld a,(LINK_USB_DEVICE_MASK+1)
	ld (link_os_usb_device_mask+1),a

	; usb_Init(link_usb_event_cb, NULL, link_usb_std_desc, $008D0C)
	ld de,$008D0C
	push de
	ld de,link_usb_std_desc
	push de
	ld de,0
	push de
	ld de,link_usb_event_cb
	push de
	call usb_Init_vec
	ex de,hl
	ld hl,12
	add hl,sp
	ld sp,hl
	ex de,hl
	add hl,de
	or a
	sbc hl,de
	jr z,_lsu_ok

	pop af
	ld mb,a
	pop iy
	ld de,LinkErrUsbInit
	AJUMP(LinkFailWithErr)

_lsu_ok:
	ld a,1
	ld (link_usb_inited),a
	ld (link_active),a
	ld a,LINK_STAT_WAITING
	ld (link_status),a
	call link_sync_z80_hooks
	call link_pump_usb

	pop af
	ld mb,a
	pop iy
	or a
	ret

LINK_USB_PHY_TEST = $E20114 ; CE USB PHY test/mode register
LINK_USB_UNPLUG_BIT = 0
LINK_USB_OS_INIT = $D177B7 ; TI-OS USB stack initialization flag
LINK_BOOT_USB_RESET = $0003F4 ; boot_USBResetChip
LINK_BOOT_USB_RESET_TIMERS = $0004F0 ; boot_USBResetTimers
LINK_BOOT_USB_ENABLE_TIMERS = $0004F8 ; boot_USBEnableTimers
LINK_USB_OTG_MASK = $E20088
LINK_USB_INT_ROUTE = $E200C4
LINK_USB_GLOBAL_MASK = $E20130
LINK_USB_CONTROL_MASK = $E20134
LINK_USB_RX_MASK = $E20138
LINK_USB_TX_MASK = $E2013A
LINK_USB_DEVICE_MASK = $E2013C

;-------------------------------------------------------------------------------
; Stop USB cleanly and release USBDRVCE RAM block (0 bytes overhead in solo play!)
; Safe to call at any time (even if already unloaded or in Z80/custom HW settings).
;-------------------------------------------------------------------------------
LinkUnloadUSBDRVCE:
	xor a
	ld (link_active),a
	call link_sync_z80_hooks

	ld a,(link_usb_inited)
	or a
	jr z,_luusb_skip_cleanup

	push iy
	ld a,mb
	push af
	ld a,$D0
	ld mb,a
	ld iy,flags

	ld a,(link_usb_configured)
	or a
	jr z,_luusb_no_bye
	; Best-effort BYE notification before shutting down USB
	ld a,LINK_PKT_BYE
	ld b,0
	ld c,0
	ld e,0
	call link_queue_pkt
	ld b,16
_luusb_bye_pump:
	push bc
	call link_pump_usb
	pop bc
	djnz _luusb_bye_pump
_luusb_no_bye:
	xor a
	ld (link_usb_inited),a
	call usb_Cleanup_vec
	; Keep the PHY logically unplugged until the OS owns its interrupts.
	; Closing the endpoints alone leaves Windows with our custom device.
	ld hl,LINK_USB_PHY_TEST
	set LINK_USB_UNPLUG_BIT,(hl)
	ld a,1
	ld (link_usb_os_reattach),a
	; Allow the PC to observe removal before TI-OS can handle the port.
	ld b,20
_
	push bc
	 call _Delay10ms
	pop bc
	djnz -_

	pop af
	ld mb,a
	pop iy

_luusb_skip_cleanup:
	call link_reset_session_ram

	ld a,(link_usb_loaded)
	or a
	jr z,_luusb_done
	xor a
	ld (link_usb_loaded),a
	ld hl,(link_usb_ram_base)
	ld de,(link_usb_ram_size)
	ACALL(DelMemSafe)
	or a
	sbc hl,hl
	ld (link_usb_ram_base),hl
	ld (link_usb_ram_size),hl
_luusb_done:
	ld a,(link_status)
	cp LINK_STAT_BK_ERR
	jr z,_luusb_keep_err
	ld a,LINK_STAT_DISC
	ld (link_status),a
_luusb_keep_err:
	ret

LinkReattachToOS:
	ld a,(link_usb_os_reattach)
	or a
	ret z
	xor a
	ld (link_usb_os_reattach),a
	; Reset only the USB controller. Its endpoint zero can still be
	; configured for the link driver after a simple PHY detach.
	ld a,i
	push af
	 di
	 push iy
	  call LINK_BOOT_USB_RESET
	  ; usb_Init calls boot_USBDisableTimers. usb_Cleanup leaves them
	  ; off, so restoring the CPU interrupt mask alone is insufficient.
	  call LINK_BOOT_USB_RESET_TIMERS
	  xor a
	  ld (LINK_USB_OS_INIT),a
	  call LINK_BOOT_USB_ENABLE_TIMERS
	 pop iy
	; Restore only interrupt masks and routing, not active DMA or
	; endpoints. TI-OS will enumerate the device at a fresh address.
	ld a,(link_os_usb_otg_mask)
	ld (LINK_USB_OTG_MASK),a
	ld a,(link_os_usb_otg_mask+1)
	ld (LINK_USB_OTG_MASK+1),a
	ld a,(link_os_usb_int_route)
	ld (LINK_USB_INT_ROUTE),a
	ld a,(link_os_usb_control_mask)
	ld (LINK_USB_CONTROL_MASK),a
	ld a,(link_os_usb_rx_mask)
	ld (LINK_USB_RX_MASK),a
	ld a,(link_os_usb_tx_mask)
	ld (LINK_USB_TX_MASK),a
	ld a,(link_os_usb_device_mask)
	ld (LINK_USB_DEVICE_MASK),a
	ld a,(link_os_usb_device_mask+1)
	ld (LINK_USB_DEVICE_MASK+1),a
	ld a,(link_os_usb_global_mask)
	ld (LINK_USB_GLOBAL_MASK),a
	ld hl,LINK_USB_PHY_TEST
	res LINK_USB_UNPLUG_BIT,(hl)
	pop af
	ret po
	ei
	ret

;-------------------------------------------------------------------------------
; Write compressed AppVar from raw CRAM data (shared helper for <ROM>Bk0 & <ROM>SAV).
; Format: [1 byte comp_type (0=raw, 1=LZF) | payload], matching DecompressFile!
; Inputs: HL = AppVar name pointer (in RAM, e.g. ROMName),
;         IX = raw source data ptr, BC = raw length.
; Note: Uses vRam/vram_tiles_start for lzf_compress! Must run with TI-OS settings.
;       Callers must use ACALL_SAFERET (calls Arc_Unarc_Safe).
; Output: Carry CLEAR on success; Carry SET on error (DE = err offset in arc_start).
;-------------------------------------------------------------------------------
LinkWriteCompressedAppVar:
	push hl ; save name ptr
	 push bc ; save raw len
	  push ix ; save raw src
	   lea hl,ix
	   call lzf_compress ; HL = compressed length in lzf_compress_buffer ($D40000)
	  pop ix ; IX = raw src
	 pop bc  ; BC = raw len
	 or a
	 sbc hl,bc
	 jr c,_lwcav_use_lzf
	 ; Raw is smaller or equal -> store comp_type=0
	 xor a
	 ld (LINK_TMP_COMPTYP),a
	 ld (LINK_TMP_COMPLEN),bc
	 ld (LINK_TMP_COMPSRC),ix
	 jr _lwcav_check_same
_lwcav_use_lzf:
	 add hl,bc
	 ld a,1
	 ld (LINK_TMP_COMPTYP),a
	 ld (LINK_TMP_COMPLEN),hl
	 ld hl,lzf_compress_buffer
	 ld (LINK_TMP_COMPSRC),hl

_lwcav_check_same:
	pop hl ; HL = name ptr (e.g. ROMName)
	push hl
	 ACALL(LookUpAppvar)
	 jr c,_lwcav_need_write
	 jr nz,_lwcav_chk_arc
	 ; Old copy is unarchived in RAM: delete it now to free RAM before InsertMemSafe
	 pop hl
	 push hl
	  call DelVarByName
	 jr _lwcav_need_write
_lwcav_chk_arc:
	 ; Archived copy exists: compare size == 1 + LINK_TMP_COMPLEN
	 push hl
	  ld hl,(LINK_TMP_COMPLEN)
	  inc hl
	  or a
	  sbc hl,bc
	 pop hl
	 jr nz,_lwcav_need_write
	 ; Compare comp_type byte
	 ld a,(LINK_TMP_COMPTYP)
	 cp (hl)
	 jr nz,_lwcav_need_write
	 ; Compare payload bytes
	 inc hl
	 ld de,(LINK_TMP_COMPSRC)
	 ld bc,(LINK_TMP_COMPLEN)
	 ld a,b
	 or c
	 jr z,_lwcav_identical
	 call memcmp
	 jr z,_lwcav_identical
	 jr _lwcav_need_write

_lwcav_identical:
	pop hl
	or a
	ret

_lwcav_need_write:
	; Allocate tail block via InsertMemSafe BEFORE deleting any archived copy
	; (checks _MemChk safely without risking old var deletion on low RAM)
	ld hl,(asm_prgm_size)
	ld de,userMem
	add hl,de
	ld de,(LINK_TMP_COMPLEN)
	inc de \ inc de \ inc de ; +2 appvar len +1 comp_type
	ACALL(InsertMemSafe)
	jr nc,_lwcav_ram_ok
	pop hl
	ld de,LinkErrLowMem
	scf
	ret

_lwcav_ram_ok:
	; DE = allocated block, BC = size (3 + comp_len)
	push de ; save allocated block ptr
	 ; Fill [2-byte data size (= 1 + comp_len) | comp_type | payload]
	 ex de,hl
	 ld de,(LINK_TMP_COMPLEN)
	 inc de ; 1 + comp_len
	 ld (hl),e
	 inc hl
	 ld (hl),d
	 inc hl
	 ld a,(LINK_TMP_COMPTYP)
	 ld (hl),a
	 inc hl
	 ex de,hl
	 ld hl,(LINK_TMP_COMPSRC)
	 ld bc,(LINK_TMP_COMPLEN)
	 ld a,b
	 or c
	 jr z,_lwcav_copied
	 ldir
_lwcav_copied:
	pop de ; DE = allocated block ptr (userMem tail)
	pop hl ; HL = name ptr
	push hl
	 push de
	  call DelVarByName ; Remove old archived copy safely (does not shift userMem)
	 pop de
	pop hl
	push hl
	 ACALL(ConvertMemToFile)
	pop hl
	call _Mov9ToOP1
	call Arc_Unarc_Safe
	ret nc
	ld de,LinkErrArcFull
	scf
	ret

;-------------------------------------------------------------------------------
; Create & verify on-calc recovery backup <ROM>Bk0 from live (cram_start).
; Must run after RestoreOriginalHardwareSettings. Callers use ACALL_SAFERET.
; Output: Carry CLEAR on verified success; Carry SET (link_err_msg_ptr set) on failure.
;-------------------------------------------------------------------------------
LinkSaveBackupAndVerify:
	ld bc,(cram_size)
	ld a,b
	or c
	jr nz,_lsbv_has_cram
	ld a,1
	ld (link_backup_verified),a
	ld (link_backup_present),a
	or a
	ret

_lsbv_has_cram:
	ACALL(GetLinkBackupFileName) ; HL = ROMName (<ROM>Bk0)
	ld ix,(cram_start)
	ACALL_SAFERET(LinkWriteCompressedAppVar)
	jr nc,_lsbv_verify
	AJUMP(LinkFailWithErr)

_lsbv_verify:
	; Verify readback from Archive: must exist, be archived (nz), decompress to exact cram_size,
	; and match every byte of live (cram_start).
	ACALL(GetLinkBackupFileName)
	ACALL(LookUpAppvar)
	jr nc,_lsbv_found_bk
	ld de,LinkErrVerify1 ; not found
	jr _lsbv_verify_fail_de

_lsbv_found_bk:
	jr nz,_lsbv_in_arc
	ld de,LinkErrVerify2 ; still in RAM, not archived
	jr _lsbv_verify_fail_de

_lsbv_in_arc:
	ACALL(DecompressFile)  ; output: decompress_buffer ($D40000), BC = decompressed size
	ld hl,(cram_size)
	or a
	sbc hl,bc
	jr z,_lsbv_size_ok
	ld de,LinkErrVerify3 ; decompressed size != cram_size
	jr _lsbv_verify_fail_de

_lsbv_size_ok:
	ld hl,decompress_buffer
	ld de,(cram_start)
	call memcmp
	jr z,_lsbv_ok
	; Compute mismatch offset (HL - 1 - decompress_buffer) and both bytes
	dec hl
	dec de
	ld a,(de)
	ld c,a           ; C = live CRAM byte
	ld a,(hl)
	ld b,a           ; B = decompressed byte
	ld de,decompress_buffer
	or a
	sbc hl,de        ; HL = mismatch offset
	push bc
	 push hl
	  ld de,0
	  ld e,c
	  push de        ; arg3: live CRAM byte
	  ld e,b
	  push de        ; arg2: decompressed byte
	  push hl        ; arg1: offset
	  APTR(LinkErrVerify4Fmt)
	  push hl        ; fmt
	  ld hl,link_ctrl_buf
	  push hl        ; dst
	  call _sprintf
	  ld hl,15
	  add hl,sp
	  ld sp,hl
	 pop hl
	pop bc
	xor a
	ld (link_backup_verified),a
	ld de,0
	AJUMP(LinkFailWithErr)
_lsbv_verify_fail_de:
	xor a
	ld (link_backup_verified),a
	AJUMP(LinkFailWithErr)

_lsbv_ok:
	ld a,1
	ld (link_backup_verified),a
	ld (link_backup_present),a
	or a
	ret

;-------------------------------------------------------------------------------
; Manually restore <ROM>Bk0 into live (cram_start) AND <ROM>SAV in Archive.
; Preserves <ROM>Bk0! Callers use ACALL_SAFERET.
; Output: Carry CLEAR on success; Carry SET on error (link_err_msg_ptr set).
;-------------------------------------------------------------------------------
LinkRestoreBackup:
	ld bc,(cram_size)
	ld a,b
	or c
	jr nz,_lrb_has_cram
	or a
	ret

_lrb_has_cram:
	ACALL(GetLinkBackupFileName)
	ACALL(LookUpAppvar)
	jr nc,_lrb_found
	ld de,LinkErrNoBackup
	AJUMP(LinkFailWithErr)

_lrb_found:
	ACALL(DecompressFile)
	ld hl,(cram_size)
	or a
	sbc hl,bc
	jr z,_lrb_size_ok
	ld de,LinkErrBadBackup
	AJUMP(LinkFailWithErr)

_lrb_size_ok:
	; Restore live CRAM buffer cleanly
	ld hl,decompress_buffer
	ld de,(cram_start)
	ld bc,(cram_size)
	ldir

	; Also persist restored save into <ROM>SAV in Archive
	ACALL(GetLinkSAVFileName) ; HL = ROMName (<ROM>SAV)
	ld ix,(cram_start)
	ld bc,(cram_size)
	ACALL_SAFERET(LinkWriteCompressedAppVar)
	jr nc,_lrb_saved
	AJUMP(LinkFailWithErr)

_lrb_saved:
	xor a
	ld (link_unexpected_disc),a
	ld a,LINK_STAT_DISC
	ld (link_status),a
	or a
	ret

;-------------------------------------------------------------------------------
; Handler called from setup.asm (NewExitReason) when link_pending_op != 0.
; Hardware is in original TI-OS mode; USBDRVCE is not yet started (or gets unloaded).
;-------------------------------------------------------------------------------
HandleLinkPendingOp:
	xor a
	ld (exitReason),a
	ld a,(link_pending_op)
	ld b,a
	xor a
	ld (link_pending_op),a
	dec b
	jr z,_hlpo_connect
	dec b
	jr z,_hlpo_restore
	AJUMP(DeleteInGameFinish)

_hlpo_connect:
	; 1. Verify or create on-calculator recovery backup BEFORE starting USB
	ld a,(link_backup_verified)
	or a
	jr nz,_hlpo_bk_ok
	ACALL_SAFERET(LinkSaveBackupAndVerify)
	jr c,_hlpo_return_menu ; Refuse to open link session if backup/verify failed!
_hlpo_bk_ok:
	; 2. Load & relocate USBDRVCE into RAM while TI-OS memory routines are active
	ACALL_SAFERET(LinkLoadUSBDRVCE)
	jr c,_hlpo_return_menu
	; 3. Start USBDRVCE in TI-OS hardware mode (before SetCustomHardwareSettings)
	ACALL(LinkStartUSB)
	jr nc,_hlpo_usb_ok
	; If usb_Init failed, unload cleanly and show error in Link Cable menu
	ACALL(LinkUnloadUSBDRVCE)
	jr _hlpo_return_menu
_hlpo_usb_ok:
	ACALL(SetCustomHardwareSettings)
	jr _hlpo_menu_no_hw

_hlpo_return_menu:
	ACALL(SetCustomHardwareSettings)
_hlpo_menu_no_hw:
	ld a,LinkCableMenuIndex
	ld (current_menu),a
	AJUMP(DeleteInGameOpenMenu)

_hlpo_restore:
	ACALL_SAFERET(LinkRestoreBackup)
	jr c,_hlpo_return_menu
	; Reboot Game Boy cleanly with restored save in (cram_start) and <ROM>SAV
	AJUMP(RestartFromHere)

;-------------------------------------------------------------------------------
; Check if <ROM>Bk0 exists in Archive (must run with TI-OS settings, MB=$D0, IY=flags!)
; Updates (link_backup_present). Preserves nothing.
;-------------------------------------------------------------------------------
LinkRefreshBackupFlag:
	ld bc,(cram_size)
	ld a,b
	or c
	jr nz,_lrbf_chk
	xor a
	ld (link_backup_present),a
	ret
_lrbf_chk:
	ACALL(GetLinkBackupFileName)
	ACALL(LookUpAppvar)
	jr c,_lrbf_none
	jr z,_lrbf_none ; require archived (nz)
	ld a,1
	ld (link_backup_present),a
	ret
_lrbf_none:
	xor a
	ld (link_backup_present),a
	ret

;-------------------------------------------------------------------------------
; Service USB in every pause screen while the link is active.
; Only the Link Cable screen needs a redraw for link status changes.
; Input: none. Output: A = 1 if menu should redraw immediately, else 0.
; Preserves IX, IY, MB cleanly.
;-------------------------------------------------------------------------------
LinkPollMenu:
	ld a,(link_usb_inited)
	or a
	jr z,_lpm_chk_dirty

	push ix
	push iy
	ld a,mb
	push af
	ld a,$D0
	ld mb,a
	ld iy,flags

	; Configuration discovered during the previous poll can now continue.
#ifdef LINK_TRACE
	ld a,1
	call link_trace_stage
#endif
	ACALL(LinkHostConfigurePending)
	call link_pump_usb
	call usb_GetRole_vec
	ld a,l
	and USB_ROLE_DEVICE_MASK
	xor USB_ROLE_DEVICE_MASK
	ld hl,link_usb_is_host
	cp (hl)
	jr z,_lpm_role_same
	ld (hl),a
	ld a,1
	ld (link_ui_dirty),a
_lpm_role_same:

	ld a,(link_usb_configured)
	or a
	jr z,_lpm_no_hello
	ld hl,link_keepalive_div
	inc (hl)
	ld a,(hl)
	and $7F
	jr nz,_lpm_no_hello
	ld a,LINK_PKT_HELLO
	ld b,0
	ld c,0
	ld e,0
	call link_queue_pkt
_lpm_no_hello:
	pop af
	ld mb,a
	pop iy
	pop ix

_lpm_chk_dirty:
	ld a,(current_menu)
	cp LinkCableMenuIndex
	jr z,_
	xor a
	ret
_
	ld a,(link_ui_dirty)
	or a
	ret z
	xor a
	ld (link_ui_dirty),a
	ld a,1
	ret

;-------------------------------------------------------------------------------
; Menu display callback for ITEM_LINK_INFO items (item_type_data = info_id).
; Input: A = info_id (0=Status, 1=Mode, 2=Peer, 3=Backup, 4=Connect button)
; Output: HL = pointer to display string in ArcBase (or error msg), B=0, C=0
; MUST preserve DE! (draw_menu_title expects DE = menu format ptr)
; MUST NOT call TI-OS ROM variable syscalls (SetCustomHardwareSettings has MB=$D4).
;-------------------------------------------------------------------------------
ItemDisplayLinkInfo:
	push de
	or a
	jr z,_idli_status
	dec a
	jr nz,_idli_check_peer
	AJUMP(_idli_mode)
_idli_check_peer:
	dec a
	jr nz,_idli_check_backup
	AJUMP(_idli_peer)
_idli_check_backup:
	dec a
	jr nz,_idli_btn
	AJUMP(_idli_backup)
_idli_btn:
	ld a,(link_usb_inited)
	or a
	jr nz,_idli_btn_disc
	APTR(LinkStrBtnConnect)
	AJUMP(_idli_ret)
_idli_btn_disc:
	APTR(LinkStrBtnDisconnect)
	AJUMP(_idli_ret)

_idli_status:
	ld a,(link_status)
	cp LINK_STAT_WAITING
	jr nz,_idli_s2
	APTR(LinkStrWaiting)
	jr _idli_ret
_idli_s2:
	cp LINK_STAT_PC_DEV
	jr nz,_idli_s3
	APTR(LinkStrConnDev)
	jr _idli_ret
_idli_s3:
	cp LINK_STAT_HOST
	jr nz,_idli_s4
	APTR(LinkStrConnHost)
	jr _idli_ret
_idli_s4:
	cp LINK_STAT_LOST
	jr nz,_idli_s5
	APTR(LinkStrLost)
	jr _idli_ret
_idli_s5:
	cp LINK_STAT_BK_ERR
	jr nz,_idli_s0
	ld hl,(link_err_msg_ptr)
	add hl,de
	or a
	sbc hl,de
	jr nz,_idli_s5_arc
	ld hl,link_ctrl_buf
	jr _idli_ret
_idli_s5_arc:
	ex de,hl
	ld hl,(ArcBase)
	add hl,de
	jr _idli_ret
_idli_s0:
	APTR(LinkStrDisc)
_idli_ret:
	ld bc,0
	pop de
	ret

_idli_mode:
	ld a,(link_role_mode)
	cp LINK_ROLE_DEVICE
	jr nz,_idli_m2
	APTR(LinkStrModeDev)
	jr _idli_ret
_idli_m2:
	cp LINK_ROLE_HOST
	jr nz,_idli_m0
	APTR(LinkStrModeHost)
	jr _idli_ret
_idli_m0:
	ld a,(link_usb_is_host)
	or a
	jr z,_idli_m_auto
	APTR(LinkStrModeHost)
	jr _idli_ret
_idli_m_auto:
	APTR(LinkStrModeAuto)
	jr _idli_ret

_idli_peer:
	ld a,(link_peer_ready)
	or a
	jr nz,_idli_p_rdy
	ld a,(link_usb_configured)
	or a
	jr nz,_idli_p_usb
	ld a,(link_host_cfg_state)
	cp LINK_HOST_WRONG_PEER
	jr z,_idli_p_wrong
	cp LINK_HOST_FAILED
	jr z,_idli_p_failed
	or a
	jr nz,_idli_p_setup
	APTR(LinkStrPeerNone)
	jr _idli_ret
_idli_p_wrong:
	APTR(LinkStrPeerWrong)
	jr _idli_ret
_idli_p_failed:
	APTR(LinkStrPeerFailed)
	jr _idli_ret
_idli_p_setup:
	APTR(LinkStrPeerSetup)
	jr _idli_ret
_idli_p_usb:
	APTR(LinkStrPeerUsb)
	AJUMP(_idli_ret)
_idli_p_rdy:
	APTR(LinkStrPeerReady)
	AJUMP(_idli_ret)

_idli_backup:
	ld bc,(cram_size)
	ld a,b
	or c
	jr nz,_idli_bk_cram
	APTR(LinkStrBkNA)
	jr _idli_bk_ret
_idli_bk_cram:
	ld a,(link_backup_verified)
	or a
	jr z,_idli_bk_chk
	APTR(LinkStrBkVerified)
	jr _idli_bk_ret
_idli_bk_chk:
	ld a,(link_backup_present)
	or a
	jr z,_idli_bk_none
	APTR(LinkStrBkSaved)
	jr _idli_bk_ret
_idli_bk_none:
	APTR(LinkStrBkNone)
_idli_bk_ret:
	ld bc,0
	pop de
	ret

;-------------------------------------------------------------------------------
; Menu command handlers (dispatched from CmdList in menu.asm)
;-------------------------------------------------------------------------------
CmdLinkConnect:
	ld a,(link_usb_inited)
	or a
	jr z,_clc_connect
	; Disconnect cleanly right inside the menu
	ACALL(LinkUnloadUSBDRVCE)
	ld a,(link_unexpected_disc)
	or a
	jr nz,_clc_keep_bk_flag
	; Clear verified flag on intentional disconnect so next connect captures fresh save
	xor a
	ld (link_backup_verified),a
_clc_keep_bk_flag:
	xor a
	ld (link_unexpected_disc),a
	ld a,LINK_STAT_DISC
	ld (link_status),a
	AJUMP(menu_loop_redraw)

_clc_connect:
	ld a,1
	ld (link_pending_op),a
	ld a,RestartExitReason ; nonzero exit triggers NewExitReason -> HandleLinkPendingOp
	AJUMP(CmdExit)

CmdLinkRestore:
	; Refresh backup check first so user gets immediate feedback if none exists
	ld bc,(cram_size)
	ld a,b
	or c
	jr nz,_clr_chk_var
	ld de,LinkErrNoCram
	ACALL(LinkFailWithErr)
	AJUMP(menu_loop_redraw)
_clr_chk_var:
	ld a,(link_backup_present)
	or a
	jr nz,_clr_confirm
	ld de,LinkErrNoBackup
	ACALL(LinkFailWithErr)
	AJUMP(menu_loop_redraw)
_clr_confirm:
	ld de,ConfirmRestoreBackup
	ld hl,ROMName
	ACALL(ShowConfirmationDialog)
	jr nz,_clr_yes
	AJUMP(redraw_current_menu_trampoline)
_clr_yes:
	ld a,2
	ld (link_pending_op),a
	ld a,RestartExitReason
	AJUMP(CmdExit)

;-------------------------------------------------------------------------------
; Strings (inside arc_start)
;-------------------------------------------------------------------------------
ConfirmRestoreBackup:
	.db "Restore pre-link save backup?\nUnsaved progress will be lost.",0

LinkLostOverlayMessage:
	.db "Link lost! Backup kept",0

LinkStrDisc:          .db "Disconnected",0
LinkStrWaiting:       .db "Waiting for peer...",0
LinkStrConnDev:       .db "Connected (PC/Dev)",0
LinkStrConnHost:      .db "Connected (Host)",0
LinkStrLost:          .db "Link lost (Bk kept)",0

LinkStrModeAuto:      .db "USB Auto",0
LinkStrModeDev:       .db "PC / Device",0
LinkStrModeHost:      .db "Host (Mini-A)",0

LinkStrPeerNone:      .db "Not connected",0
LinkStrPeerUsb:       .db "USB attached",0
LinkStrPeerReady:     .db "Crystal peer ready",0
LinkStrPeerWrong:     .db "Wrong USB peer",0
LinkStrPeerFailed:    .db "USB setup failed",0
LinkStrPeerSetup:     .db "Setting up USB...",0

LinkStrBkNA:          .db "N/A (no save RAM)",0
LinkStrBkNone:        .db "None",0
LinkStrBkSaved:       .db "Saved (Archived)",0
LinkStrBkVerified:    .db "Verified (Arc)",0

LinkStrBtnConnect:    .db "Connect Link Cable",0
LinkStrBtnDisconnect: .db "Disconnect Link Cable",0

LinkErrNoUSBDRV:      .db "USBDRVCE appvar missing",0
LinkErrUsbArc:        .db "Archive USBDRVCE failed",0
LinkErrBadUSBDRV:     .db "Invalid USBDRVCE appvar",0
LinkErrLowMem:        .db "Not enough free RAM",0
LinkErrArcFull:       .db "Archive save/GC failed",0
LinkErrVerify:        .db "Backup verify failed!",0
LinkErrVerify1:       .db "Verify fail: not found",0
LinkErrVerify2:       .db "Verify fail: in RAM",0
LinkErrVerify3:       .db "Verify fail: bad size",0
LinkErrVerify4:       .db "Verify fail: data diff",0
LinkErrVerify4Fmt:    .db "Diff %04X:%02X!=%02X",0
LinkErrUsbInit:       .db "USB init failed",0
LinkErrNoBackup:      .db "No backup found",0
LinkErrBadBackup:     .db "Backup data corrupt",0
LinkErrNoCram:        .db "ROM has no save RAM",0

;-------------------------------------------------------------------------------
; USB Event & Host Enumeration Handlers (called via AJUMP trampolines in link_ram)
; Preserves IX. Returns HL/A = 0 (USB_SUCCESS) or 1 (USB_IGNORE).
;-------------------------------------------------------------------------------
LinkUsbEventHandler:
	push ix
	ld ix,0
	add ix,sp
	ld a,(link_usb_inited)
	or a
	jr z,_lueh_success
	ld a,(ix+6) ; event enum low byte

	cp USB_ROLE_CHANGED_EV
	jr z,_lueh_drop
	cp USB_DEV_DISC_EV
	jr z,_lueh_drop
	cp USB_DEV_DIS_EV
	jr nz,_lueh_not_disc
_lueh_drop:
	ACALL(LinkOnUsbDrop)
_lueh_success:
	xor a
	sbc hl,hl
	pop ix
	ret

_lueh_ignore:
	ld hl,USB_IGNORE_CODE
	ld a,l
	pop ix
	ret

_lueh_not_disc:
	cp USB_DEV_CONN_EV
	jr nz,_lueh_not_conn
	call usb_GetRole_vec
	bit USB_ROLE_DEVICE_BIT,l
	jr nz,_lueh_success
	ld hl,(ix+9)
	push hl
	call usb_ResetDevice_vec
	pop bc
	jr _lueh_success

_lueh_not_conn:
	cp USB_DEV_ENA_EV
	jr nz,_lueh_not_ena
	call usb_GetRole_vec
	bit USB_ROLE_DEVICE_BIT,l
	jr nz,_lueh_dev_ena
	ld hl,(ix+9)
	ld (link_usb_dev),hl
	ACALL(LinkHostStartEnum)
	jr _lueh_success
_lueh_dev_ena:
	ACALL(LinkSetupDeviceEps)
	jr _lueh_success

_lueh_not_ena:
	cp USB_HOST_CFG_EV
	jr nz,_lueh_not_cfg
	call usb_GetRole_vec
	bit USB_ROLE_DEVICE_BIT,l
	jr z,_lueh_success
	ACALL(LinkSetupDeviceEps)
	jr _lueh_success

_lueh_not_cfg:
	cp USB_DEF_SETUP_EV
	jr nz,_lueh_success
	call usb_GetRole_vec
	bit USB_ROLE_DEVICE_BIT,l
	jr z,_lueh_success
	ld iy,(ix+9) ; setup packet
	ld a,(iy+0) ; bmRequestType
	cp $40 ; HostToDevice | Vendor | Device
	jr nz,_lueh_chk_caps
	ld a,(iy+1) ; bRequest
	cp $FF
	jr nz,_lueh_success
	xor a
	ld (link_probe_listener),a
	ld a,(iy+2) ; wValue low: 1=clock source, 2=listener
	cp 2
	jr nz,_
	ld (link_probe_listener),a
_
	ACALL(LinkEnsureDevHandle)
	jr nz,_
	AJUMP(_lueh_ignore)
_
	ld hl,(link_usb_dev)
	ld de,0
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	jr nz,_lueh_sched0
	AJUMP(_lueh_ignore)
_lueh_sched0:
	ld bc,0
	push bc
	ld bc,link_ctrl_cb
	push bc
	ld bc,link_ctrl_buf
	push bc
	ld bc,(ix+9)
	push bc
	push hl
	call usb_SchedCtrlXfer_vec
	ld hl,15
	add hl,sp
	ld sp,hl
	ld a,1
	ld (link_host_handshake),a
	ld (link_ui_dirty),a
	ACALL(LinkSetupDeviceEps)
	AJUMP(_lueh_ignore)

_lueh_chk_caps:
	cp $C0 ; DeviceToHost | Vendor | Device
	jr nz,_lueh_done_far
	ld a,(iy+1)
	cp $FE
	jr nz,_lueh_done_far
	ACALL(LinkEnsureDevHandle)
	jr z,_lueh_done_far
	ld hl,link_ctrl_buf
	ld (hl),'T' \ inc hl
	ld (hl),'B' \ inc hl
	ld (hl),'L' \ inc hl
	ld (hl),'1'
	ld hl,(link_usb_dev)
	ld de,0
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	jr z,_lueh_ign_far
	ld bc,0
	push bc
	ld bc,link_ctrl_cb
	push bc
	ld bc,link_ctrl_buf
	push bc
	ld bc,(ix+9)
	push bc
	push hl
	call usb_SchedCtrlXfer_vec
	ld hl,15
	add hl,sp
	ld sp,hl
_lueh_ign_far:
	AJUMP(_lueh_ignore)
_lueh_done_far:
	AJUMP(_lueh_success)

LinkEnsureDevHandle:
	ld hl,(link_usb_dev)
	add hl,de
	or a
	sbc hl,de
	ret nz
	ld de,USB_SKIP_HUBS | USB_SKIP_DISABLED
	push de
	ld de,0
	push de
	push de
	call usb_FindDevice_vec
	pop bc
	pop bc
	pop bc
	ld (link_usb_dev),hl
	add hl,de
	or a
	sbc hl,de
	ret

LinkSetupDeviceEps:
	ld a,(link_usb_configured)
	or a
	ret nz
	ACALL(LinkEnsureDevHandle)
	ret z
	ld hl,(link_usb_dev)
	ld de,$81
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	ret z
	ld (link_ep_tx),hl
	ld de,USB_AUTO_TERMINATE
	push de
	push hl
	call usb_SetEndpointFlags_vec
	pop bc
	pop bc

	ld hl,(link_usb_dev)
	ld de,$02
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	ret z
	ld (link_ep_rx),hl
	ld de,USB_AUTO_TERMINATE
	push de
	push hl
	call usb_SetEndpointFlags_vec
	pop bc
	pop bc

	ld a,LINK_ROLE_DEVICE
	ld (link_role_mode),a
	ld a,1
	ld (link_usb_configured),a
	ld a,LINK_STAT_PC_DEV
	ld (link_status),a
	ld a,1
	ld (link_ui_dirty),a
	ld a,LINK_PKT_HELLO
	ld b,0
	ld c,0
	ld e,0
	jp link_queue_pkt

LinkHostStartEnum:
	ld hl,(link_usb_dev)
	add hl,de
	or a
	sbc hl,de
	ret z
	ld a,LINK_HOST_READ_CFG
	ld (link_host_cfg_state),a
	ld a,1
	ld (link_ui_dirty),a
	ld hl,link_ctrl_setup
	ld (hl),$80 \ inc hl
	ld (hl),6   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),2   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),32  \ inc hl
	ld (hl),0
	ld hl,(link_usb_dev)
	ld de,0
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	jr nz,_lhse_schedule
	AJUMP(_lhcp_abort)
_lhse_schedule:
	ld de,0
	push de
	ld de,link_host_enum_cb
	push de
	ld de,link_ctrl_buf
	push de
	ld de,link_ctrl_setup
	push de
	push hl
	call usb_SchedCtrlXfer_vec
	ex de,hl
	ld hl,15
	add hl,sp
	ld sp,hl
	or a
	sbc hl,hl
	sbc hl,de
	ret z
	AJUMP(_lhcp_abort)

LinkHostEnumCb:
	push ix
	ld ix,0
	add ix,sp
	ld a,(link_usb_inited)
	or a
	jr z,_lhe_done
	ld a,(ix+9)
	or a
	jr nz,_lhe_abort
	ld a,(link_host_cfg_state)
	cp LINK_HOST_READ_CFG
	jr z,_lhe_got_cfg
	cp LINK_HOST_HANDSHAKE
	jr nz,_lhe_done
	AJUMP(_lhe_vendor_done)
_lhe_abort:
	ACALL(_lhcp_abort)
_lhe_done:
	xor a
	sbc hl,hl
	pop ix
	ret

_lhe_got_cfg:
	; The stock TI-OS USB interface can also report a 32-byte config.
	; Compare the complete descriptor before sending SET_CONFIGURATION
	; or the TIBOYLNK vendor handshake to the attached device.
	ld hl,(ix+12)
	ld de,32
	or a
	sbc hl,de
	jr nz,_lhe_wrong_peer
	ld hl,link_ctrl_buf
	ld de,link_usb_cfg_desc
	ld bc,32
	call memcmp
	jr nz,_lhe_wrong_peer
	ld a,LINK_HOST_CONFIGURE
	ld (link_host_cfg_state),a
	ld a,1
	ld (link_ui_dirty),a
	jr _lhe_done
_lhe_wrong_peer:
	ld a,LINK_HOST_WRONG_PEER
	ld (link_host_cfg_state),a
	ld a,1
	ld (link_ui_dirty),a
	jr _lhe_done

LinkHostConfigurePending:
	ld a,(link_host_cfg_state)
	cp LINK_HOST_CONFIGURE
	ret nz
	ld a,LINK_HOST_SET_CFG
	ld (link_host_cfg_state),a
	; usb_SetConfiguration enables interrupts and HALTs while waiting for USB.
	; Give it the TI-OS timer as a wake source while the emulator menu is paused.
	ld hl,mpIntEnable
	ld bc,(hl)
	push bc
	set 4,(hl)
	ld a,(mpKeypadScanMode)
	push af
	ld de,32
	push de
	ld de,link_ctrl_buf
	push de
	ld de,(link_usb_dev)
	push de
	call usb_SetConfiguration_vec
	di
	pop bc
	pop bc
	pop bc
	pop af
	; TI-OS interrupts during the blocking USB wait switch the keypad
	; away from the emulator's continuous row-by-row scan.
	ld (mpKeypadScanMode),a
	pop bc
	ld (mpIntEnable),bc
	add hl,de
	or a
	sbc hl,de
	jr nz,_lhcp_abort
	ld a,(link_host_cfg_state)
	cp LINK_HOST_SET_CFG
	ret nz ; A disconnect or role change invalidated the transfer.
	ld a,LINK_HOST_HANDSHAKE
	ld (link_host_cfg_state),a
	ld hl,link_ctrl_setup
	ld (hl),$40 \ inc hl
	ld (hl),$FF \ inc hl
	ld (hl),2   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),0   \ inc hl
	ld (hl),0
	ld hl,(link_usb_dev)
	ld de,0
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	jr z,_lhcp_abort
	ld de,0
	push de
	ld de,link_host_enum_cb
	push de
	ld de,link_ctrl_buf
	push de
	ld de,link_ctrl_setup
	push de
	push hl
	call usb_SchedCtrlXfer_vec
	ex de,hl
	ld hl,15
	add hl,sp
	ld sp,hl
	ex de,hl
	add hl,de
	or a
	sbc hl,de
	ret z
_lhcp_abort:
	ld a,LINK_HOST_FAILED
	ld (link_host_cfg_state),a
	ld a,1
	ld (link_ui_dirty),a
	ret

_lhe_vendor_done:
	ld a,LINK_HOST_IDLE
	ld (link_host_cfg_state),a
	ld hl,(link_usb_dev)
	ld de,$02
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	jr nz,_lhe_v1
_lhe_abort_far:
	AJUMP(_lhe_abort)
_lhe_v1:
	ld (link_ep_tx),hl
	ld de,USB_AUTO_TERMINATE
	push de
	push hl
	call usb_SetEndpointFlags_vec
	pop bc
	pop bc

	ld hl,(link_usb_dev)
	ld de,$81
	push de
	push hl
	call usb_GetDeviceEndpoint_vec
	pop bc
	pop bc
	add hl,de
	or a
	sbc hl,de
	jr z,_lhe_abort_far
	ld (link_ep_rx),hl
	ld de,USB_AUTO_TERMINATE
	push de
	push hl
	call usb_SetEndpointFlags_vec
	pop bc
	pop bc

	ld a,LINK_ROLE_HOST
	ld (link_role_mode),a
	ld a,1
	ld (link_usb_configured),a
	ld (link_host_handshake),a
	ld (link_ui_dirty),a
	ld a,LINK_STAT_HOST
	ld (link_status),a
	ld a,LINK_PKT_HELLO
	ld b,0
	ld c,0
	ld e,0
	call link_queue_pkt
	AJUMP(_lhe_done)

LinkOnUsbDrop:
	ld a,(link_usb_configured)
	or a
	jr z,_drop_clear
	ld a,(link_active)
	or a
	jr z,_drop_clear
	ld a,1
	ld (link_unexpected_disc),a
	ld (link_disc_msg_pending),a
	ld a,LINK_STAT_LOST
	ld (link_status),a
	xor a
	ld (link_active),a
	call link_sync_z80_hooks
	jr _drop_clear_eps
_drop_clear:
	ld a,(link_usb_inited)
	or a
	jr z,_drop_clear_eps
	ld a,LINK_STAT_WAITING
	ld (link_status),a
_drop_clear_eps:
	xor a
	ld (link_usb_configured),a
	ld (link_host_handshake),a
	ld (link_peer_ready),a
	ld (link_peer_slave_armed),a
	ld (link_peer_serial_ttl),a
	ld (link_probe_reply_ttl),a
	ld (link_role_mode),a
	ld (link_tx_busy),a
	ld (link_rx_busy),a
	ld (link_tx_pending),a
	ld (link_host_cfg_state),a
	or a
	sbc hl,hl
	ld (link_usb_dev),hl
	ld (link_ep_tx),hl
	ld (link_ep_rx),hl
	ld a,1
	ld (link_ui_dirty),a
	ret
