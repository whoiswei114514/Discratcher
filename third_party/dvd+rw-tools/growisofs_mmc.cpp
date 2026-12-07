/*
 * Discratcher Win64 patches (2026-12-06):
 * - Include <stdint.h> and use intptr_t for ioctl_fd and fumount(intptr_t).
 * - Emit explicit OPC status line and wait_for_unit() if SEND OPC returns
 *   OP IN PROGRESS (0x20407) or LONG WRITE IN PROGRESS (0x20408).
 * - Prevent DAO WRITE(10) timeout from decaying to 60s (use fixed 600s in DAO,
 *   180s non-DAO) and decouple lead-in 0x20408 drain state from WRITE timeout.
 * - Emit QPC millisecond diagnostics on slow (>=500ms) or failed WRITE(10).
 * - Coordinate Win32 3-handle burn lock acquisition and ordered teardown across
 *   all finalize/_exit paths.
 * - Match ImgBurn DVD-R DAO setup sequence: configure speed via SET STREAMING
 *   (0xB6, unconditional with Tolerance=10b 0xAC 0x14 and exact WSD End LBA)
 *   before Mode Page 0x05 setup and OPC.
 * - Replace 40 Hz 0x20408 WRITE+0x5C+0x4A storm with quiet 250ms 6-byte
 *   TEST UNIT READY polling and emit [SETUP] hex traces + test_write max_sectors.
 *
 * Discratcher Win64 patches (2026-12-07):
 * - Match ImgBurn VA 0x475F1D..0x475FB8 direct WRITE(10) 0x20408 retry
 *   pacing without 0x00 TEST UNIT READY / 0x5C / 0x4A: Lead-In (LBA < 672)
 *   uses 0/5/10/20 ms backoff and Data Zone uses 0/1/5 ms backoff with an
 *   elapsed-time 600s safety limit (replacing the 250ms sleep that exceeded
 *   post-Lead-In drive buffer drain and caused LBA 832 relink failures),
 *   while throttling redundant 0x20408 [QPC] log lines.
 * - Clear media_written = 0 on ALL fatal WRITE failures so atexit finalize never
 *   sends FLUSH CACHE (0x35) after a failed WRITE(10) (e.g. 03/0C/00).
 * - Propagate strict wait_for_unit() / flush_cache() / OPC errors so mid-flush
 *   transport timeouts, SK=06 resets, or deferred SK=03 errors exit non-zero.
 * - Reserve full ISO track blocks in minus_r_reserve_track() even when
 *   DISCRATCHER_GROWISOFS_MAX_SECTORS truncates Test Write, and expose
 *   disarm_media_written() so truncated Test Write skips SYNC CACHE cleanly.
 * - Track door_locked / transport_aborted state so ALL finalize/_exit paths
 *   (and setup aborts) unconditionally unlock the tray (0x1E prevent=0) unless
 *   a transport/UA abort occurred, preventing permanently locked trays on 03/0C/00.
 * - Align DVD-R DAO setup closer to ImgBurn/NativeScsi: best-effort initial
 *   0x35 SYNC CACHE after 0x1E (prevent=1), skip 0x4A GET EVENT between 0x54 OPC
 *   and 0x53 RESERVE TRACK, wait via wait_for_unit() after RESERVE TRACK only
 *   when 0x53 returns 0x20407/0x20408, add initial 0x5C probe, and retry 0x54
 *   once after 0x53 if pre-reserve OPC returned in < 1000 ms.
 */
#ifndef _LARGEFILE_SOURCE
#define _LARGEFILE_SOURCE
#endif
#ifndef _LARGEFILE64_SOURCE
#define _LARGEFILE64_SOURCE
#endif
#ifndef _FILE_OFFSET_BITS
#define _FILE_OFFSET_BITS 64
#endif
#if defined(__linux)
/* ... and "engage" glibc large file support */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#endif

#include "transport.hxx"

#include <stdint.h>
#include <time.h>
#include <sys/types.h>

#define SIGS_BLOCK	1
#define SIGS_UNBLOCK	0
extern "C" void sigs_mask (int);
extern "C" void atsignals (void (*)(void));

#define	DVD_1X	1352	// 1385 * 1000 / 1024
#define BD_1X	4390	// 4495.5 * 1000 / 1024

static int		media_written=0,next_track=1,
			is_dao=0,quickgrown=0,do_reload=1,
			_1x=DVD_1X,_64k=0,bdr_plus_pow=0,
			door_locked=0,transport_aborted=0,
			opc_ran_before_reserve=0;
static int64_t		opc_before_reserve_ms=-1;
static unsigned int	stdnap=(256*1000)/DVD_1X,// measured in milliseconds
			buf_size=512;		// measured in KBs
static class __velocity__ {
    private:
	int value;
    public:
	int operator=(int v)	{ if (v>=_1x)	stdnap=(buf_size*500)/v;
				  else		stdnap=(buf_size*500)/_1x;
				  return value = v;
				}
	operator int()		{ return value; }
} velocity;

static void         *ioctl_handle=(void *)-1;
#ifndef ioctl_fd
#define ioctl_fd ((intptr_t)ioctl_handle) /* Discratcher Win64 patch 2026-12-06 */
#endif

static unsigned int  next_wr_addr=1;	// it starts as boolean
static unsigned int  dao_blocks=0;
static unsigned int  cap2kstart=0;
static unsigned char formats[260],disc_info[32];

extern "C" {
extern int	dvd_compat,test_write,no_reload,mmc_profile,_argc,
		wrvfy,no_opc,spare;
extern double	speed_factor;
extern char	*ioctl_device,**_argv;
}

extern "C"
int __1x (void) { return _1x; }

extern "C"
int fumount (intptr_t fd) /* Discratcher Win64 patch 2026-12-06 */
{ Scsi_Command cmd;
  return cmd.umount(fd);
}

static inline void mark_transport_abort_if_needed(const Scsi_Command &cmd, int err)
{
#ifdef _WIN32
    if (!cmd.last_io_ok() || cmd.last_short_write())
    {   transport_aborted = 1;
	return;
    }
#else
    (void)cmd;
#endif
    if (err > 0 && (err & 0xF0000) == 0x60000)
	transport_aborted = 1;
}

static void ensure_door_unlocked(void)
{
    if (!door_locked || transport_aborted)
	return;
    if (ioctl_handle == NULL || ioctl_handle == (void *)-1)
    {   door_locked = 0;
	return;
    }
#ifdef _WIN32
    DWORD saved_gle = GetLastError();
#endif
    int saved_errno = errno;
    Scsi_Command cmd(ioctl_handle);
    cmd[0] = 0x1E;	// ALLOW MEDIA REMOVAL
    cmd[4] = 0;
    cmd[5] = 0;
    cmd.timeout(5);
    (void)cmd.transport();
    door_locked = 0;
    errno = saved_errno;
#ifdef _WIN32
    SetLastError(saved_gle);
#endif
}

static void early_exit_unlock_atexit(void);
static void early_signal_unlock(void);

#ifdef _WIN32
extern "C"
int win32_lock_and_isolate (void **p_ioctl_handle, int vol_crt_fd, int engage_exclusive)
{ HANDLE active_h = INVALID_HANDLE_VALUE;
    if (p_ioctl_handle == NULL || *p_ioctl_handle == (void *)-1)
	return (errno = EINVAL, -1);
    if (win32_acquire_burn_locks((HANDLE)(*p_ioctl_handle), vol_crt_fd, engage_exclusive, &active_h) != 0)
	return -1;
    *p_ioctl_handle = (void *)active_h;
    ioctl_handle = (void *)active_h;
    return 0;
}

static inline void win32_finalize_release_locks(void)
{
    ioctl_handle = (void *)-1;
    win32_release_burn_locks();
}

static inline int win32_env_flag(const char *name)
{
    const char *v = getenv(name);
    return (v != NULL && v[0] != '\0' && strcmp(v, "0") != 0) ? 1 : 0;
}
#endif

static void early_exit_unlock_atexit(void)
{
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
}

static void early_signal_unlock(void)
{
    early_exit_unlock_atexit();
    _exit(EINTR);
}

extern "C"
void disarm_media_written (void)
{
#ifdef _WIN32
    if (media_written && win32_trace_mode() > 0)
    {	DWORD saved_gle = GetLastError();
	int saved_c_errno = *_errno();
	LARGE_INTEGER qt;
	win32_qpc_now(&qt);
	fprintf (stderr, "[SETUP] +%" PRId64 "ms TEST_WRITE_MAX_SECTORS_DISARM_FLUSH\n",
		 win32_qpc_since_epoch_ms(qt));
	fflush (stderr);
	*_errno() = saved_c_errno;
	SetLastError(saved_gle);
    }
#endif
    media_written = 0;
}

extern "C"
int media_reload (char *name=NULL,struct stat *sb=NULL,unsigned int cap2k=0)
{   if (name==NULL)
    {	Scsi_Command cmd(ioctl_handle);

	pioneer_stop (cmd);

#if defined(RELOAD_NEVER_NEEDED)
#undef RELOAD_NEVER_NEEDED
#define RELOAD_NEVER_NEEDED 1
#else
#define RELOAD_NEVER_NEEDED 0
#endif
	if (RELOAD_NEVER_NEEDED || no_reload>0)
	{   cmd[0] = 0x1E;	// ALLOW MEDIA REMOVAL
	    cmd[5] = 0;
	    cmd.transport ();
	    door_locked = 0;
#ifdef _WIN32
	    // MMC-5 §4.3.4.3 requires medium reload after DVD-R Test Write so the
	    // drive clears simulated track state in RAM. When caller did NOT pass
	    // "notray" (no_reload <= 0), cycle Eject -> Load cleanly on Windows too.
	    if (test_write && no_reload <= 0)
	    {	cmd[0] = 0x1B;	// START/STOP UNIT
		cmd[4] = 0x2;	// "Eject"
		cmd[5] = 0;
		cmd.timeout(60);
		if (cmd.transport() == 0 && no_reload == 0)
		{   poll (NULL,0,1500);
		    cmd[0] = 0x1B;	// START/STOP UNIT
		    cmd[4] = 0x3;	// "Load"
		    cmd[5] = 0;
		    cmd.timeout(60);
		    if (cmd.transport() == 0)
			wait_for_unit (cmd);
		}
	    }
#endif
	    return (errno=0);
	}
#if !RELOAD_NEVER_NEEDED

	char fdstr[12],cap2kstr[12];
	int n;
	
	if ((n=fcntl (ioctl_fd,F_GETFD))<0) n=0;
	fcntl (ioctl_fd,F_SETFD,n&~FD_CLOEXEC);

	sprintf (fdstr,"%ld",ioctl_fd);
	sprintf (cap2kstr,"%u",cap2kstart);
	execlp(_argv[0],no_reload<0?"-eject":"-reload",
			fdstr,ioctl_device,cap2kstr,(void *)NULL);
    }
    else
    {
	{ Scsi_Command  cmd;
	  unsigned char c[8];
	  unsigned int  cap2kend;

	    if (!cmd.associate (name,sb)) return 1;

	    cmd[0] = 0x25;	// READ CAPACITY
	    cmd[9] = 0;
	    if (!cmd.transport (READ,c,sizeof(c)))
		cap2kend = c[0]<<24|c[1]<<16|c[2]<<8|c[3];
	    else
		cap2kend = (unsigned int)-1;

	    if (cmd.is_reload_needed(cap2k==cap2kend))
	    {	fprintf (stderr,"%s: reloading tray\n",name);
		cmd[0] = 0x1E;		// ALLOW MEDIA REMOVAL
		cmd[5] = 0;
		if (cmd.transport ()) return 1;

		while (1)	// Pioneer DVR-x05 needs this...
		{   cmd[0] = 0x1B;	// START/STOP UNIT
		    cmd[1] = 0x1;	// "IMMED"
		    cmd[4] = 0x2;	// "Eject"
		    cmd[5] = 0;
		    if (cmd.transport() == 0x20407) // "OP IN PROGRESS"
		    {	poll (NULL,0,333);
			continue;
		    }
		    break;
		}
		// yes, once again, non-"IMMED"...
		cmd[0] = 0x1B;		// START/STOP UNIT
		cmd[4] = 0x2;		// "Eject"
		cmd[5] = 0;
		if (cmd.transport()) return 1;
	    }
#if defined(__sun) || defined(sun)
	    else if (volmgt_running())
	    {	setuid(getuid());
		execl("/usr/bin/volrmmount","volrmmount","-i",name,(void*)NULL);
		return 0;	// not normally reached
	    }
	    else if (1)
	    {	char srlink[256],*dsk;
		static char dev[]="/dev/dsk/";
		int len;

		/* this basically handles /dev/rsrN link */
		if ((len=readlink(name,srlink,sizeof(srlink)-1))>0 &&
		    (srlink[len]='\0',(dsk=strstr(srlink,"dsk/"))!=NULL))
		{   name=(char *)alloca(sizeof(dev)+strlen(dsk+4)+1);
		    strcpy(name,dev), strcat(name,dsk+4);
		}
		setuid(getuid());
		execl("/usr/bin/rmmount","rmmount",name,(void*)NULL);
		return 0;	// not reached on SunOS 5.11
	    }
#endif
	    else return 0;	// m-m-m-m! patched kernel:-)
	}
	if (no_reload>=0)
	{ Scsi_Command cmd;
	    if (cmd.associate (name,sb))
	    {	cmd[0] = 0x1B;		// START/STOP UNIT
		cmd[1] = 0x1;		// "IMMED"
		cmd[4] = 0x3;		// "Load"
		cmd[5] = 0;
		cmd.transport ();
	    }
	    errno=0;	// ignore all errors on load
	}
	return 0;
#endif
    }

  return 1;
}

extern "C"
int get_mmc_profile (void *fd)
{ Scsi_Command cmd(fd);
  unsigned char buf[8],inq[128];
  int profile=0,once=1,blank=0,err;
  unsigned int len;
  
#if defined(__APPLE__) && defined(__MACH__)
  // The reason for Mac OS X specific MMCIO appearing here and there
  // is that raw SCSI requires exclusive access, while I'm not ready
  // to give it up yet...

    // I don't call INQUIRY, because kernel ensures that
    // MMCDeviceInterface is attached to an MMC device...
    if ((err=MMCIO(fd,GetConfiguration,0,0,buf,sizeof(buf))))
	sperror ("GET CONFIGURATION",err),
	exit (FATAL_START(errno));

    profile = buf[6]<<8|buf[7];
#else
    // INQUIRY is considered to be "non-intrusive" in a sense that
    // it won't interfere with any other operation nor clear sense
    // data, which might be important to retain for security reasons.

    cmd[0] = 0x12;	// INQUIRY
    cmd[4] = 36;
    cmd[5] = 0;
    if ((err=cmd.transport(READ,inq,36)))
	sperror ("INQUIRY",err),
	exit (FATAL_START(errno));

    // make sure we're talking to MMC unit, for security reasons...
    if ((inq[0]&0x1F) != 5)
	fprintf (stderr,":-( not an MMC unit!\n"),
	exit (FATAL_START(EINVAL));

    do {
	cmd[0] = 0x46;
	cmd[8] = sizeof(buf);
	cmd[9] = 0;
	if ((err=cmd.transport(READ,buf,sizeof(buf))))
	    sperror ("GET CONFIGURATION",err),
	    fprintf (stderr,":-( non-MMC unit?\n"),
	    exit (FATAL_START(errno));

        if ((profile = buf[6]<<8|buf[7]) || !once) break;

	// no media?
	cmd[0] = 0;	// TEST UNIT READY
	cmd[5] = 0;
	if ((cmd.transport()&0xFFF00) != 0x23A00) break;

	// try to load tray...
	cmd[0] = 0x1B;	// START/STOP UNIT
	cmd[4] = 0x3;	// "Load"
	cmd[5] = 0;
	if ((err=cmd.transport ()))
	    sperror ("LOAD TRAY",err),
	    exit (FATAL_START(errno));

#if 1
	wait_for_unit (cmd);
#else
	// consume sense data, most likely "MEDIA MAY HAVE CHANGED"
	cmd[0] = 0;	// TEST UNIT READY
	cmd[5] = 0;
	if ((err=cmd.transport ()) == -1)
	    sperror ("TEST UNIT READY",err),
	    exit (FATAL_START(errno));
#endif
    } while (once--);
#endif	// !Mac OS X

    if (profile==0 || (profile&0x70)==0)	// no or non-DVD/BD media...
	return profile;

    if ((profile&0xF0) == 0x40)
    { unsigned char header[16];

	_1x = BD_1X;
	_64k = 1;

	if (profile==0x41)	// BD-R SRM
	{   // Check for POW feature...
#if defined(__APPLE__) && defined(__MACH__)
	    err = MMCIO(fd,GetConfiguration,2,0x38,header,16);
#else
	    cmd[0] = 0x46;	// GET CONFIGURATION
	    cmd[1] = 2;		// ask for the only feature...
	    cmd[3] = 0x38;	// the "BD-R Pseudo-Overwrite" one
	    cmd[8] = 16;	// The feature should be there, right?
	    cmd[9] = 0;
	    err = cmd.transport (READ,header,16);
#endif
	    if (err==0 &&
		(header[0]<<24|header[1]<<16|header[2]<<8|header[3])>=12 &&
		(header[8+2]&1)==1)
		bdr_plus_pow=1;
	}

    }

#if defined(__APPLE__) && defined(__MACH__)
    err = MMCIO(fd,ReadDiscInformation,disc_info,sizeof(disc_info));
#else
    cmd[0] = 0x51;	// READ DISC INFORMATION
    cmd[8] = sizeof(disc_info);
    cmd[9] = 0;
    err = cmd.transport (READ,disc_info,sizeof(disc_info));
#endif
    if (err)
	sperror ("READ DISC INFORMATION",err),
	exit (FATAL_START(errno));

    // see if it's blank media
    if ((disc_info[2]&3) == 0)	blank=0x10000;

    if (profile != 0x1A && profile != 0x2A &&		// DVD+RW
	profile != 0x13 && profile != 0x12 &&		// DVD-R[AM]
	profile != 0x43 && !(profile == 0x41 && blank))	// BD-R[E]
	return blank|profile;

#if defined(__APPLE__) && defined(__MACH__)
    err = MMCIO(fd,ReadFormatCapacities,formats,12);
#else
    cmd[0] = 0x23;	// READ FORMAT CAPACITIES
    cmd[8] = 12;
    cmd[9] = 0;
    err = cmd.transport (READ,formats,12);
#endif
    if (err)
	sperror ("READ FORMAT CAPACITIES",err),
	exit (FATAL_START(errno));

    len = formats[3];
    if (len&7 || len<16)
	fprintf (stderr,":-( FORMAT allocaion length isn't sane"),
	exit (FATAL_START(EINVAL));

#if defined(__APPLE__) && defined(__MACH__)
    err = MMCIO(fd,ReadFormatCapacities,formats,4+len);
#else
    cmd[0] = 0x23;	// READ FORMAT CAPACITIES
    cmd[7] = (4+len)>>8;
    cmd[8] = (4+len)&0xFF;
    cmd[9] = 0;
    err = cmd.transport (READ,formats,4+len);
#endif
    if (err)
	sperror ("READ FORMAT CAPACITIES",err),
	exit (FATAL_START(errno));

    if (len != formats[3])
	fprintf (stderr,":-( parameter length inconsistency\n"),
	exit(FATAL_START(EINVAL));

    // see if it's not formatted
    if ((formats[8]&3) != 2) blank = 0x10000;

  return blank|profile;
}

static unsigned int get_2k_capacity (Scsi_Command &cmd,void *fd=NULL)
{ unsigned char	buf[32];
  unsigned int	ret=0;
  unsigned int	nwa,free_blocks;
  int		i,obligatory,len,err;

    obligatory=0x00;
    switch (mmc_profile&0xFFFF)
    {	case 0x1A:		// DVD+RW
	    obligatory=0x26;
	case 0x13:		// DVD-RW Restricted Overwrite
	    for (i=8,len=formats[3];i<len;i+=8)
		if ((formats [4+i+4]>>2) == obligatory) break;

	    if (i==len)
	    {	fprintf (stderr,":-( can't locate obligatory format descriptor\n");
		return 0;
	    }

	    ret  = formats[4+i+0]<<24;
	    ret |= formats[4+i+1]<<16;
	    ret |= formats[4+i+2]<<8;
	    ret |= formats[4+i+3];
	    nwa = formats[4+5]<<16|formats[4+6]<<8|formats[4+7];
	    if (nwa>2048)	ret *= nwa/2048;
	    else if (nwa<2048)	ret /= 2048/nwa;
	    break;

	case 0x12:		// DVD-RAM
	    // As for the moment of this writing I don't format DVD-RAM.
	    // Therefore I just pull formatted capacity for now...
	    ret  = formats[4+0]<<24;
	    ret |= formats[4+1]<<16;
	    ret |= formats[4+2]<<8;
	    ret |= formats[4+3];
	    nwa = formats[4+5]<<16|formats[4+6]<<8|formats[4+7];
	    if (nwa>2048)	ret *= nwa/2048;
	    else if (nwa<2048)	ret /= 2048/nwa;
	    break;

	case 0x11:		// DVD-R
	case 0x14:		// DVD-RW Sequential
	case 0x15:		// DVD-R Dual Layer Sequential
	case 0x16:		// DVD-R Dual Layer Jump
	case 0x1B:		// DVD+R
	case 0x2B:		// DVD+R Double Layer
	case 0x41:		// BD-R SRM
#if defined(__APPLE__) && defined(__MACH__)
	    if (fd)
		err = MMCIO(fd,ReadTrackInformation,1,next_track,buf,sizeof(buf));
	    else
#endif
	    {	cmd[0] = 0x52;	// READ TRACK INFORMATION
		cmd[1] = 1;
		cmd[4] = next_track>>8;
		cmd[5] = next_track&0xFF;	// last track, set up earlier
		cmd[8] = sizeof(buf);
		cmd[9] = 0;
		err = cmd.transport (READ,buf,sizeof(buf));
	    }
	    if (err)
	    {	sperror ("READ TRACK INFORMATION",err);
		return 0;
	    }

	    nwa = 0;
	    if (buf[7]&1 && !bdr_plus_pow)	// NWA_V
	    {	nwa  = buf[12]<<24;
		nwa |= buf[13]<<16;
		nwa |= buf[14]<<8;
		nwa |= buf[15];
	    }
	    free_blocks  = buf[16]<<24;
	    free_blocks |= buf[17]<<16;
	    free_blocks |= buf[18]<<8;
	    free_blocks |= buf[19];
	    ret = nwa + free_blocks;
	    break;

	case 0x43:		// BD-RE
	    // just pull formatted capacity for now...
	    ret  = formats[4+0]<<24;
	    ret |= formats[4+1]<<16;
	    ret |= formats[4+2]<<8;
	    ret |= formats[4+3];
	    break;

	default:
	    break;
    }

  return ret;
}

extern "C"
off64_t get_capacity (void *fd)
{ Scsi_Command	cmd(fd);
  return (off64_t)get_2k_capacity(cmd,fd)*2048;
}

extern "C"
float get_buffer_stats (void *fd)
{ Scsi_Command		cmd(fd);
  unsigned char		bcap[12];
  unsigned int		bsize,bfree;
  int			err;

    cmd[0] = 0x5C;              // READ BUFFER CAPACITY
    cmd[8] = sizeof(bcap);
    cmd[9] = 0;
    if ((err=cmd.transport (READ,bcap,sizeof(bcap))))
	return -1.0f;

    bsize = bcap[4]<<24|bcap[5]<<16|bcap[6]<<8|bcap[7];
    bfree = bcap[8]<<24|bcap[9]<<16|bcap[10]<<8|bcap[11];

  return bsize ? (1.0f - (float)bfree/(float)bsize) : 0.0f;
}

ssize_t poor_mans_pwrite64 (int fd,const void *_buff,size_t size,off64_t foff)
{ Scsi_Command		cmd(ioctl_handle);	/* screw first argument */
  const unsigned char  *buff=(const unsigned char *)_buff;
  unsigned int		lba,nbl;
  int			retries=0,errcode;
  int			busy_active=0;
#ifdef _WIN32
  LARGE_INTEGER		busy_qpc_t0 = { { 0, 0 } };
#else
  long			busy_start_ms=0;
#endif
  static int		leadin_drain=-1;

    if (foff&0x7FFF || size&0x7FFF)	// 32K block size
    {	media_written = 0;
	return (errno=EINVAL,-1);
    }

    lba = (unsigned int)(foff/2048);
    nbl = (unsigned int)(size/2048);

    if (!media_written && next_wr_addr)
    {	if ((lba+nbl) <= next_wr_addr)
	    return size;
	else if (next_wr_addr > lba)
	    nbl  -= (next_wr_addr-lba),
	    size -= (next_wr_addr-lba)<<11,
	    buff += (next_wr_addr-lba)<<11,
	    lba   = next_wr_addr;
    }
#if defined(__sun) || defined(sun)
    else    next_wr_addr = lba;
#endif

    if (leadin_drain<0) leadin_drain=is_dao;

    { static unsigned int first_wr_addr=0;

	if (!media_written)
	{   sigs_mask (SIGS_BLOCK); first_wr_addr = lba;	}
	else if (lba >= (first_wr_addr+buf_size/2)) // measured in 2KBs!
	{   sigs_mask (SIGS_UNBLOCK);			}
    }

    if (dao_blocks!=0 && (lba+nbl)>dao_blocks)
	nbl = dao_blocks-lba;

    while (1)
    {	cmd[0] = wrvfy?0x2E:0x2A;	// WRITE [AND VERIFY] (10)
	cmd[2] = (lba>>24)&0xff;	// Logical Block Addrss
	cmd[3] = (lba>>16)&0xff;
	cmd[4] = (lba>>8)&0xff;
	cmd[5] = lba&0xff;
	cmd[7] = (nbl>>8)&0xff;
	cmd[8] = nbl&0xff;
	cmd[9] = 0;
#if 0
	cmd[0] = 0xAA;			// WRITE(12)
	cmd[2] = (lba>>24)&0xff;	// Logical Block Addrss
	cmd[3] = (lba>>16)&0xff;
	cmd[4] = (lba>>8)&0xff;
	cmd[5] = lba&0xff;
	cmd[8] = (nbl>>8)&0xff;
	cmd[9] = nbl&0xff;
	cmd[10] = 0x80;			// "Streaming"
	cmd[11] = 0;
#endif
	//
	// Discratcher patch (2026-12-06): keep DAO WRITE(10) timeout at 600s
	// across the entire burn without decaying to 60s after lead-in, so
	// firmware walking-OPC / zone-recalibration pauses >60s never trigger
	// host-initiated USBSTOR port resets. Non-DAO retains 180s.
	// Optional DISCRATCHER_GROWISOFS_TIMEOUT_S ("legacy" or 1..108000)
	// supports single-variable timeout A/B forensics on the same binary.
	//
	{ static int timeout_cfg_mode = -2;
	    if (timeout_cfg_mode == -2)
	    {	const char *tcfg = getenv("DISCRATCHER_GROWISOFS_TIMEOUT_S");
		if (tcfg == NULL || tcfg[0] == '\0')
		    timeout_cfg_mode = 0;
		else if (strcmp(tcfg, "legacy") == 0 || strcmp(tcfg, "LEGACY") == 0)
		    timeout_cfg_mode = -1;
		else
		{   char *endp = NULL;
		    long v = strtol(tcfg, &endp, 10);
		    if (endp != tcfg && *endp == '\0' && v >= 1L && v <= 108000L)
			timeout_cfg_mode = (int)v;
		    else
			timeout_cfg_mode = 0;
		}
	    }
	    if (timeout_cfg_mode == -1)
		cmd.timeout(leadin_drain ? 180 : 60);
	    else if (timeout_cfg_mode > 0)
		cmd.timeout(is_dao ? timeout_cfg_mode : (timeout_cfg_mode > 180 ? timeout_cfg_mode : 180));
	    else
		cmd.timeout(is_dao ? 600 : 180);
	}
	//
	// It should also be noted that under Linux these values
	// (if actually respected by kernel!) can turn out bogus.
	// The problem is that I scale them to milliseconds as
	// documentation requires/implies, while kernel treats
	// them as "jiffies." I could/should have used HZ macro
	// (or sysconf(_SC_CLK_TCK)), but recent kernels maintain
	// own higher HZ value and disrespects the user-land one.
	// Sending them down as milliseconds is just safer...
	//
#ifdef _WIN32
	{ int trace_mode = win32_trace_mode();
	    int log_window = (trace_mode == 2) ||
		(trace_mode == 1 &&
		 (lba <= 672U || (lba >= 64000U && lba <= 70000U) ||
		  (lba >= 83500U && lba <= 84200U) ||
		  (lba >= 100700U && lba <= 100900U)));
	    unsigned int wr_op = wrvfy ? 0x2EU : 0x2AU;
	    const char *wr_name = wrvfy ? "WRITE_VERIFY(10)" : "WRITE(10)";
	    LARGE_INTEGER qpc_t0, qpc_t1;
	    if (log_window)
	    {	LARGE_INTEGER qpc_bl, qpc_br;
		uint64_t begin_utc = 0;
		win32_qpc_utc_bracket(&qpc_bl, &begin_utc, &qpc_br);
		int64_t begin_ms = win32_qpc_since_epoch_ms(qpc_br);
		fprintf (stderr,
			 "[QPC +%" PRId64 "ms] BEGIN %s cdb=0x%02X cdb_hex=%02X00%08X00%04X00 LBA=%u(0x%x) nbl=%u req=%zu timeout=%ds pid=%lu tid=%lu qpc_freq=%" PRId64 " qpcL=%" PRId64 " utc100ns=%" PRIu64 " qpcR=%" PRId64 "\n",
			 begin_ms,
			 wr_name,
			 wr_op,
			 wr_op, lba, (unsigned int)(nbl & 0xFFFFU),
			 lba, lba, nbl,
			 size,
			 cmd.current_timeout(),
			 (unsigned long)GetCurrentProcessId(),
			 (unsigned long)GetCurrentThreadId(),
			 win32_qpc_freq_hz(),
			 (int64_t)qpc_bl.QuadPart,
			 begin_utc,
			 (int64_t)qpc_br.QuadPart);
		fflush (stderr);
	    }
	    /* Sample actual WRITE start AFTER fflush(stderr) so pipe I/O is excluded */
	    win32_qpc_now(&qpc_t0);
	    errcode = cmd.transport (WRITE,(void *)buff,size);
	    DWORD saved_gle = GetLastError();
	    int saved_c_errno = *_errno();
	    win32_qpc_now(&qpc_t1);
	    int64_t elapsed_ms = win32_qpc_delta_ms(qpc_t0, qpc_t1);
	    int is_busy_retry = (errcode == 0x20408);
	    if (elapsed_ms >= 500 || (errcode != 0 && (!is_busy_retry || retries == 0 || (retries % 50) == 0)) || log_window)
	    {	LARGE_INTEGER qpc_el, qpc_er;
		uint64_t end_utc = 0;
		win32_qpc_utc_bracket(&qpc_el, &end_utc, &qpc_er);
		int64_t since_ms = win32_qpc_since_epoch_ms(qpc_t1);
		char scsi_buf[16];
		if (cmd.last_io_ok())
		    snprintf(scsi_buf, sizeof(scsi_buf), "0x%02x", (unsigned int)cmd.last_scsi_status());
		else
		    strcpy(scsi_buf, "NA");
		fprintf (stderr,
			 "[QPC +%" PRId64 "ms] %s cdb=0x%02X cdb_hex=%02X00%08X00%04X00 LBA=%u(0x%x) nbl=%u req=%zu timeout=%ds elapsed=%" PRId64 "ms err=0x%x scsi=%s win32=%lu sense_valid=%d xfer=%lu/%zu residue=%zu qpc_t0=%" PRId64 " qpc_t1=%" PRId64 " qpc_freq=%" PRId64 " qpcL=%" PRId64 " utc100ns=%" PRIu64 " qpcR=%" PRId64 "\n",
			 since_ms,
			 wr_name,
			 wr_op,
			 wr_op, lba, (unsigned int)(nbl & 0xFFFFU),
			 lba, lba, nbl,
			 size,
			 cmd.current_timeout(),
			 elapsed_ms,
			 (unsigned int)errcode,
			 scsi_buf,
			 (unsigned long)cmd.last_win32_error(),
			 cmd.last_sense_valid(),
			 (unsigned long)cmd.last_transferred(),
			 (size_t)cmd.last_requested(),
			 cmd.residue(),
			 (int64_t)qpc_t0.QuadPart,
			 (int64_t)qpc_t1.QuadPart,
			 win32_qpc_freq_hz(),
			 (int64_t)qpc_el.QuadPart,
			 end_utc,
			 (int64_t)qpc_er.QuadPart);
		fflush (stderr);
	    }
	    *_errno() = saved_c_errno;
	    SetLastError(saved_gle);
	}
	if (!errcode)
	{   if (busy_active)
	    {	DWORD saved_gle = GetLastError();
		int saved_c_errno = *_errno();
		LARGE_INTEGER busy_qpc_t1;
		win32_qpc_now(&busy_qpc_t1);
		int64_t since_ms = win32_qpc_since_epoch_ms(busy_qpc_t1);
		int64_t busy_ms = win32_qpc_delta_ms(busy_qpc_t0, busy_qpc_t1);
		fprintf (stderr,
			 "[QPC +%" PRId64 "ms] BUSY_0x20408 LBA=%u(0x%x) waited=%" PRId64 "ms tur_polls=0 write_retries=%d\n",
			 since_ms, lba, lba, busy_ms, retries);
		fflush (stderr);
		*_errno() = saved_c_errno;
		SetLastError(saved_gle);
	    }
	    break;
	}
#else
	if (!(errcode=cmd.transport (WRITE,(void *)buff,size)))
	{   if (busy_active)
	    {	long busy_ms = (long)(getmsecs() - busy_start_ms);
		fprintf (stderr,
			 "[QPC] BUSY_0x20408 LBA=%u(0x%x) waited=%ldms tur_polls=0 write_retries=%d\n",
			 lba, lba, busy_ms, retries);
		fflush (stderr);
	    }
	    break;
	}
#endif

	//--- WRITE failed ---//
#if defined(__sun) || defined(sun)
	//
	// Solaris can slice USB WRITEs to multiple ones. Here I try
	// to find out which slice has failed. I expect we get here
	// only when we re-enter the loop...
	//
	if (lba==next_wr_addr &&
	    errcode==0x52102)		// "INVALID ADDRESS FOR WRITE"
	{ unsigned char track[32];

	    cmd[0] = 0x52;		// READ TRACK INFORMATION
	    cmd[1] = 1;
	    cmd[4] = next_track>>8;
	    cmd[5] = next_track&0xFF;
	    cmd[8] = sizeof(track);
	    cmd[9] = 0;
	    if (!cmd.transport (READ,track,sizeof(track)))
	    {	if (track[7]&1)	// NWA_V
		{   next_wr_addr  = track[12]<<24;
		    next_wr_addr |= track[13]<<16;
		    next_wr_addr |= track[14]<<8;
		    next_wr_addr |= track[15];
		    if (lba<next_wr_addr && (lba+nbl)>next_wr_addr)
		    {	nbl  -= next_wr_addr-lba,
			size -= (next_wr_addr-lba)<<11,
			buff += (next_wr_addr-lba)<<11,
			lba   = next_wr_addr;
			continue;
		    }
		}
	    }
	}
#endif

	if (errcode==0x20408)		// "LONG WRITE IN PROGRESS"
	{   // Discratcher patch (2026-12-07): match ImgBurn VA 0x475F1D..0x475FB8
	    // direct WRITE(10) retry pacing without 0x00 TUR / 0x5C / 0x4A.
	    // Lead-In (< 672): 0/5/10/20 ms so host always wakes before the ~70 ms
	    // drive buffer drain after Lead-In completes (avoiding LBA 832 relink
	    // failures caused by 250 ms sleep). Data Zone (>= 672): 0/1/5 ms.
	    if (!busy_active)
	    {	busy_active = 1;
#ifdef _WIN32
		win32_qpc_now(&busy_qpc_t0);
#else
		busy_start_ms = (long)getmsecs();
#endif
	    }
	    if (leadin_drain > 0)
		leadin_drain = -1;

#ifdef _WIN32
	    {   LARGE_INTEGER busy_now;
		win32_qpc_now(&busy_now);
		if (win32_qpc_delta_ms(busy_qpc_t0, busy_now) >= 600000LL)
		    goto write_failed;
	    }
#else
	    if ((long)(getmsecs() - busy_start_ms) >= 600000L)
		goto write_failed;
#endif
	    ++retries;
	    {   int delay_ms;
		if (lba < 672U)
		{   if (retries < 25)       delay_ms = 0;
		    else if (retries < 50)  delay_ms = 5;
		    else if (retries < 100) delay_ms = 10;
		    else                    delay_ms = 20;
		}
		else
		{   if (retries <= 50)       delay_ms = 0;
		    else if (retries <= 100) delay_ms = 1;
		    else                     delay_ms = 5;
		}
		if (delay_ms > 0)
		    poll (NULL, 0, delay_ms);
	    }
	    continue;
	}
	else if (lba==0 && errcode==0x20401)	// "IN PROCESS OF BECOMING READY"
	{   if ((handle_events(cmd) & (1<<6)))
		continue;
	    if (++retries > 3)
	    {	fprintf (stderr,":-! the LUN is still in process of becoming ready, "
		    		    "retrying in 5 secs...\n"),
		retries=0;
		sigs_mask (SIGS_UNBLOCK);
		poll (NULL,0,5000);
	    }
	    else
	    	sigs_mask (SIGS_UNBLOCK),
		poll (NULL,0,stdnap);
	    continue;
	}
	else if (errcode==0x20404 ||	// "FORMAT IN PROGRESS"
		 errcode==0x20407 ||	// "OPERATION IN PROGRESS"
		 errcode==0x52C00)	// "COMMAND SEQUENCE ERROR"
	{   // Happens under automounter control? In general I recommend
	    // to disable it! This code is a tribute to users who disregard
	    // the instructions...
	sync_cache:
	    // should I check if lba+nbl is multiple of 64K in BD case?
	    cmd[0] = 0x35;	// SYNC CACHE
	    cmd[9] = 0;
	    if (!cmd.transport())
	    {	if (++retries > 1)
	    	{   fprintf (stderr,":-! the LUN appears to be stuck at %xh, "
		    		    "retrying in 5 secs...\n",lba),
		    retries=0;
		    sigs_mask (SIGS_UNBLOCK);
		    poll (NULL,0,5000);
		}
		else if (errcode==0x52C00)
		    fprintf (stderr,":-! \"COMMAND SEQUENCE ERROR\"@LBA=%xh. "
				    "Is media being read?\n",lba);
		continue;
	    }
	    lba |= 0x40000000;	// signal "can't SYNC CACHE"
	}
    write_failed:
	mark_transport_abort_if_needed(cmd, errcode);
#ifdef _WIN32
	if (busy_active)
	{   DWORD saved_gle = GetLastError();
	    int saved_c_errno = *_errno();
	    LARGE_INTEGER busy_qpc_t1;
	    win32_qpc_now(&busy_qpc_t1);
	    int64_t since_ms = win32_qpc_since_epoch_ms(busy_qpc_t1);
	    int64_t busy_ms = win32_qpc_delta_ms(busy_qpc_t0, busy_qpc_t1);
	    fprintf (stderr,
		     "[QPC +%" PRId64 "ms] BUSY_0x20408_FAIL LBA=%u(0x%x) waited=%" PRId64 "ms tur_polls=0 write_retries=%d err=0x%x\n",
		     since_ms, lba, lba, busy_ms, retries, (unsigned int)errcode);
	    fflush (stderr);
	    *_errno() = saved_c_errno;
	    SetLastError(saved_gle);
	}
#endif
	{ char cmdname[64];
	    sprintf (cmdname,"WRITE@LBA=%xh",lba),
	    sperror (cmdname,errcode);
	}
	if (lba==0)
	{   if (ASC(errcode)==0x30)
		fprintf (stderr,":-( media is not formatted or unsupported.\n");
	    else if ((mmc_profile&0xFFFF)==0x14 /*&& ASC(errcode)==0x64*/)
		fprintf (stderr,":-( attempt to re-run with "
				"-dvd-compat -dvd-compat to engage DAO or "
				"apply full blanking procedure\n");
	}
#if 1	// safety net: leave DL sessions open and resumable...
	if ((mmc_profile&0xFFFF)==0x2B && errcode!=0x52100) media_written=0;
#endif
	// Never issue automatic atexit FLUSH CACHE / CLOSE after ANY fatal
	// WRITE failure (including 03/0C/00 Medium Error, Win32 121 timeout,
	// short WRITE, or SK=06 UA reset).
	media_written = 0;
	return -1;
    }

    next_wr_addr = lba+nbl;
    media_written = 1;

    if (leadin_drain<0) leadin_drain=0;

  return size;
}

// spare == -1	"format without spare"
// spare == 0	"format with minimal spare"
// spare >  0	"format with default descriptor"
static void bd_r_format (Scsi_Command &cmd)
{ int err,i,len;
  unsigned char descr[12],*f;

    if (spare < 0)	return;	// no format -> no spare area:-)

    len = formats[3];

    if (spare == 0)	// locate descriptor with maximum capacity
    { unsigned int max,cap;
      int j;

	i = 0;
	for (max=0,j=8;j<len;j+=8)
	{   f = formats+4+j;
	    if ((f[4]>>2) == 0x32)
	    {	cap = f[0]<<24|f[1]<<16|f[2]<<8|f[3];
		if (max < cap) max=cap,i=j;
	    }
	}
	if (i==0)
	    fprintf (stderr,":-( can't locate format 0x32 descriptor\n"),
	    exit (FATAL_START(errno=EMEDIUMTYPE));
    }
    else
	i = 8;	// grab default descriptor

    memset (descr,0,sizeof(descr));
    descr[1]=0x02;	// "IMMED" flag
    descr[3]=0x08;	// "Descriptor Lenght" (LSB)
    memcpy (descr+4,formats+4+i,5);
    descr[4+4]&=~3;	// ensure "Format Subtype" is set to SRM+POW 

    f = descr+4;
    fprintf (stderr,"%s: pre-formatting blank BD-R for %.1fGB...\n",
		    ioctl_device,(f[0]<<24|f[1]<<16|f[2]<<8|f[3])*2048.0/1e9);

    cmd[0] = 0x04;	// FORMAT UNIT
    cmd[1] = 0x11;	// "FmtData" and "Format Code"
    cmd[5] = 0;
    if ((err=cmd.transport(WRITE,descr,sizeof(descr))))
	sperror ("FORMAT UNIT",err),
	exit (FATAL_START(errno));

    wait_for_unit (cmd);

    cmd[0] = 0x35;	// FLUSH CACHE
    cmd[9] = 0;
    cmd.transport();
}

static void bd_re_format (Scsi_Command &cmd)
{ int err,i,len;
  unsigned char descr[12],*f;

    len = formats[3];

    if (spare == 0)	// locate descriptor with maximum capacity
    { unsigned int max,cap;
      int j;

	i = 0;
	for (max=0,j=8;j<len;j+=8)
	{   f = formats+4+j;
	    if ((f[4]>>2) == 0x30)
	    {	cap = f[0]<<24|f[1]<<16|f[2]<<8|f[3];
		if (max < cap) max=cap,i=j;
	    }
	}
	if (i==0)
	    fprintf (stderr,":-( can't locate format 0x30 descriptor\n"),
	    exit (FATAL_START(errno=EMEDIUMTYPE));
    }
    else if (spare < 0)	// locate descriptor 0x31
    {	for (i=8;i<len;i+=8)
	    if ((formats[4+i+4]>>2) == 0x31) break;
	if (i==len)
	    fprintf (stderr,":-( can't locate format 0x31 descriptor\n"),
	    exit (FATAL_START(errno=EMEDIUMTYPE));
    }
    else
	i = 8;	// grab default descriptor

    memset (descr,0,sizeof(descr));
    descr[1]=0x02;	// "IMMED" flag
    descr[3]=0x08;	// "Descriptor Lenght" (LSB)
    memcpy (descr+4,formats+4+i,5);

    f = descr+4;
    fprintf (stderr,"%s: pre-formatting blank BD-RE for %.1fGB...\n",
		    ioctl_device,(f[0]<<24|f[1]<<16|f[2]<<8|f[3])*2048.0/1e9);

    cmd[0] = 0x04;	// FORMAT UNIT
    cmd[1] = 0x11;	// "FmtData" and "Format Code"
    cmd[5] = 0;
    if ((err=cmd.transport(WRITE,descr,sizeof(descr))))
	sperror ("FORMAT UNIT",err),
	exit(FATAL_START(errno));

    wait_for_unit (cmd);

    cmd[0] = 0x35;	// FLUSH CACHE
    cmd[9] = 0;
    cmd.transport();
}

static void plus_rw_format (Scsi_Command &cmd)
{ int err,i,len;
  unsigned char descr[12];

    if ((formats[4+4]&3) == 1)	// Unformatted media
    {	fprintf (stderr,"%s: pre-formatting blank DVD+RW...\n",ioctl_device);

	for (i=8,len=formats[3];i<len;i+=8)
	    if ((formats [4+i+4]>>2) == 0x26) break;

	if (i==len)
	    fprintf (stderr,":-( can't locate DVD+RW format descriptor\n"),
	    exit(FATAL_START(EMEDIUMTYPE));

	memset (descr,0,sizeof(descr));
	descr[1]=0x02;		// "IMMED" flag
	descr[3]=0x08;		// "Descriptor Length" (LSB)
	memcpy (descr+4,formats+4+i,4);
	descr[8]=0x26<<2;	// "Format type" 0x26

	cmd[0] = 0x04;		// FORMAT UNIT
	cmd[1] = 0x11;		// "FmtData" and "Format Code"
	cmd[5] = 0;
	if ((err=cmd.transport(WRITE,descr,sizeof(descr))))
	    sperror ("FORMAT UNIT",err),
	    exit(FATAL_START(errno));

	wait_for_unit (cmd);

	cmd[0] = 0x35;		// FLUSH CACHE
	cmd[9] = 0;
	if ((err=cmd.transport()))
	    sperror ("FLUSH CACHE",err),
	    exit(FATAL_START(errno));
    }
}

static int plus_rw_restart_format (Scsi_Command &cmd, off64_t size)
{ unsigned char descr[12];
  unsigned int lead_out,blocks;
  int err,i,len;

    if (!dvd_compat && size!=0)
    {	blocks = (unsigned int)(size/2048);
	blocks += 15, blocks &= ~15;

	lead_out = 0;
	lead_out |= formats[4+0], lead_out <<= 8;
	lead_out |= formats[4+1], lead_out <<= 8;
	lead_out |= formats[4+2], lead_out <<= 8;
	lead_out |= formats[4+3];

	if (blocks<=lead_out)   // no need to resume format...
	    return 0;
    }

    fprintf (stderr,"%s: restarting DVD+RW format...\n",ioctl_device);

    for (i=8,len=formats[3];i<len;i+=8)
	if ((formats [4+i+4]>>2) == 0x26) break;

    if (i==len)
	fprintf (stderr,":-( can't locate DVD+RW format descriptor\n"),
	exit(FATAL_START(EMEDIUMTYPE));

    memset (descr,0,sizeof(descr));
    descr[1]=0x02;		// "IMMED" flag
    descr[3]=0x08;		// "Descriptor Length" (LSB)
#if 1
    memcpy (descr+4,formats+4+i,4);
#else
    memset (descr+4,-1,4);
#endif
    descr[8]=0x26<<2;		// "Format type" 0x26
    descr[11]=1;		// "Restart Format"

    cmd[0] = 0x04;		// FORMAT UNIT
    cmd[1] = 0x11;		// "FmtData" and "Format Code"
    cmd[5] = 0;
    if ((err=cmd.transport(WRITE,descr,sizeof(descr))))
    {	sperror ("RESTART FORMAT",err);
	return 1;
    }

    wait_for_unit(cmd);

  return 0;
}

extern "C"
int plusminus_r_C_parm (void *fd,char *C_parm)
{ unsigned int next_session, prev_session,err;
  Scsi_Command cmd(fd);
  unsigned char buf[36];

    if ((disc_info[2]&3) != 1)
	fprintf (stderr,":-( media is not appendable\n"),
	exit(FATAL_START(EMEDIUMTYPE));

    // allow to resume even --v-- incomplete sessions //
    if (((disc_info[2]>>2)&3) > 1)
	fprintf (stderr,":-( last session is not empty\n"),
	exit(FATAL_START(EMEDIUMTYPE));

    if (mmc_profile==0x41 && bdr_plus_pow)
	next_track = disc_info[6]|disc_info[11]<<8;
    else
	next_track = disc_info[5]|disc_info[10]<<8;

#if defined(__APPLE__) && defined(__MACH__)
    err = MMCIO(fd,ReadTrackInformation,1,next_track,buf,sizeof(buf));
#else
    cmd[0] = 0x52;		// READ TRACK INFORMATION
    cmd[1] = 1;
    cmd[4] = next_track>>8;
    cmd[5] = next_track;	// ask for last track
    cmd[8] = sizeof(buf);
    cmd[9] = 0;
    err = cmd.transport (READ,buf,sizeof(buf));
#endif
    if (err)
    {	sperror ("READ TRACK INFORMATION",err);
	if (ASC(err)==0x24) // hp dvd200i returns 24 if media is full
	    fprintf (stderr,":-( media must be full already\n");
	exit (FATAL_START(errno));
    }

    if (mmc_profile==0x41 && bdr_plus_pow && buf[7]&1)		// NWA_V
    {	next_session  = buf[12]<<24;
	next_session |= buf[13]<<16;
	next_session |= buf[14]<<8;
	next_session |= buf[15];
    }
    else
    {	next_session  = buf[8]<<24;	// Track Start Address
	next_session |= buf[9]<<16;
	next_session |= buf[10]<<8;
	next_session |= buf[11];
    }

    if (mmc_profile==0x41 && bdr_plus_pow)
	prev_session=0;
    else
    {	//
	// All manuals say the data is fabricated, presumably implying
	// that one should use another command. But we stick to this one
	// because kernel uses this very command to mount multi-session
	// discs.
	//
#if defined(__APPLE__) && defined(__MACH__)
	err = MMCIO(fd,ReadTableOfContents,0,1,0,buf,12);
#else
	cmd[0] = 0x43;		// READ TOC
	cmd[2] = 1;		// "Session info"
	cmd[8] = 12;
	cmd[9] = 0;
	err = cmd.transport (READ,buf,12);
#endif
	if (err)
	    sperror ("READ SESSION INFO",err),
	    exit (FATAL_START(errno));

	prev_session  = buf[8]<<24;
	prev_session |= buf[9]<<16;
	prev_session |= buf[10]<<8;
	prev_session |= buf[11];
    }

    sprintf (C_parm,"%d,%d",prev_session+16,next_session);

  return next_session;
}

static unsigned char *pull_page2A (Scsi_Command &cmd)
{ unsigned char *page2A,header[12];
  unsigned int   len,bdlen;
  int            err;

    cmd[0] = 0x5A;		// MODE SENSE
    cmd[1] = 0x08;		// "Disable Block Descriptors"
    cmd[2] = 0x2A;		// "Capabilities and Mechanical Status"
    cmd[8] = sizeof(header);	// header only to start with
    cmd[9] = 0;
    if ((err=cmd.transport(READ,header,sizeof(header))))
	sperror ("MODE SENSE#2A",err), exit(FATAL_START(errno));

    len   = (header[0]<<8|header[1])+2;
    bdlen = header[6]<<8|header[7];

    if (bdlen)	// should never happen as we set "DBD" above
    {	if (len < (8+bdlen+30))
	    fprintf (stderr,":-( LUN is impossible to bear with...\n"),
	    exit(FATAL_START(EINVAL));
    }
    else if (len < (8+2+(unsigned int)header[9]))// SANYO does this.
	len = 8+2+header[9];

    page2A = (unsigned char *)malloc(len);
    if (page2A == NULL)
	fprintf (stderr,":-( memory exhausted\n"), exit(FATAL_START(ENOMEM));

    cmd[0] = 0x5A;		// MODE SENSE
    cmd[1] = 0x08;		// "Disable Block Descriptors"
    cmd[2] = 0x2A;		// "Capabilities and Mechanical Status"
    cmd[7] = len>>8;
    cmd[8] = len;		// real length this time
    cmd[9] = 0;
    if ((err=cmd.transport(READ,page2A,len)))
	sperror ("MODE SENSE#2A",err),
	exit(FATAL_START(errno));

    len -= 2;
    if (len < ((unsigned int)page2A[0]<<8|page2A[1]))	// paranoia:-)
	page2A[0] = len>>8, page2A[1] = len;

  return page2A;
}

static int pull_velocity (Scsi_Command &cmd,unsigned char *d)
{ unsigned int len;
  int v,err;
  class autofree perf;

#if 0	// 8x AccessTek derivatives, such as OptoRite DD0405
    if ((d[4]&2) == 0)	return -1;
#endif

    len = (d[0]<<24|d[1]<<16|d[2]<<8|d[3])-4;
    if (len%16)		return -1;
    if (len==0)		return -1;	// LG GCA-4040N:-(

    len += 8;
    if (len == (8+16))
    {	velocity = d[8+ 4]<<24|d[8+ 5]<<16|d[8+ 6]<<8|d[8+ 7];
	v =        d[8+12]<<24|d[8+13]<<16|d[8+14]<<8|d[8+15];
	if (v>velocity) velocity=v;	// CAV?
    }
    else	// ZCLV
    { unsigned int n = (len-8)/16;
      unsigned char *p;

	perf = (unsigned char *)malloc (len);
	if (perf == NULL)
	    fprintf (stderr,":-( memory exhausted\n"),
	    exit(FATAL_START(ENOMEM));

	cmd[0]=0xAC;	// GET PERFORMANCE
	cmd[1]=0x14;	// Tolerance=10b + Write=1 ("Overall Write Performance")
	cmd[8]=n>>8;
	cmd[9]=n;	// real number of descriptors
	cmd[10]=0;	// ask for descriptor in effect
	cmd[11]=0;
	if ((err=cmd.transport(READ,perf,len)))
	    return -1;

	// Pick the highest speed...
	for (p=perf+8,len-=8;len;p+=16,len-=16)
	{   v=p[ 4]<<24|p[ 5]<<16|p[ 6]<<8|p[ 7];
	    if (v > velocity) velocity = v;
	    v=p[12]<<24|p[13]<<16|p[14]<<8|p[15];
	    if (v > velocity) velocity = v;	// ZCAV?
	}
    }

  return 0;
}

static int set_speed_B6h (Scsi_Command &cmd,unsigned int dvdplus,
			  unsigned char *page2A)
{ unsigned int len;
  int err;
  unsigned char d[8+16];
  class autofree perf;

    cmd[0]=0xAC;		// GET PERFORMACE
    cmd[9]=1;			// start with one descriptor
    cmd[10]=0x3;		// ask for "Write Speed Descriptor"
    cmd[11]=0;
    if ((err=cmd.transport(READ,d,sizeof(d))))
    {	sperror ("GET PERFORMANCE",err);
	fprintf (stderr,":-( falling down to SET CD SPEED\n");
	return -1;
    }

    len = (d[0]<<24|d[1]<<16|d[2]<<8|d[3])-4;

    if (len%16)			// insane length
    {	fprintf (stderr,":-( GET PERFORMANCE: insane Performance Data Length\n");
	return -1;
    }

    perf = (unsigned char *)malloc(len+=8);
    if (perf == NULL)
	fprintf (stderr,":-( memory exhausted\n"),
	exit(FATAL_START(ENOMEM));

    if (len == sizeof(d))
	memcpy (perf,d,sizeof(d));
    else
    { unsigned int n=(len-8)/16;

	cmd[0]=0xAC;		// GET PERFORMANCE
	cmd[8]=n>>8;
	cmd[9]=n;		// real number of descriptors
	cmd[10]=0x3;		// ask for "Write Speed Descriptor"
	cmd[11]=0;
	if ((err=cmd.transport(READ,perf,len)))
	    sperror ("GET PERFORMANCE",err),
	    exit (FATAL_START(errno));
    }

    int targetv=0,errp=0;
    do {
	memset (d,0,sizeof(d));
	cmd[0]=0xAC;		// GET PERFORMANCE
	cmd[1]=0x14;		// Tolerance=10b + Write=1 ("Overall Write performance")
	cmd[9]=1;
	cmd[10]=0;		// ask for descriptor in effect
	cmd[11]=0;
	if (errp || (errp=cmd.transport(READ,d,sizeof(d))))
#if 0
	    sperror ("GET CURRENT PERFORMANCE",errp),
	    exit (FATAL_START(errno));	// well, if it passed above, we
					// expect it to pass this too...
#else	// Pioneer doesn't report current speed through GET PERFORMANCE:-(
	{   emulated_err:

	    if (page2A == NULL)	return -1;

	    unsigned int  plen,hlen;

	    plen = (page2A[0]<<8|page2A[1]) + 2;
	    hlen = 8 + (page2A[6]<<8|page2A[7]);

	    unsigned char * const p = page2A + hlen;

	    if (plen<(hlen+32) || p[1]<(32-2))
		return -1;	// well, SET CD SPEED wouldn't work...

	    velocity = p[28]<<8|p[29];
	}
#endif
	else if ((errp = pull_velocity (cmd,d)) < 0)
		goto emulated_err;

	if (speed_factor != 0.0)
	{ int i,j=len-8,v,v0,v1,minv,closesti,closestv=0;
	  unsigned char *wsdp=perf+8;

	    for (minv=0x7fffffff,i=0;i<j;i+=16)
	    {	v=wsdp[i+12]<<24|wsdp[i+13]<<16|wsdp[i+14]<<8|wsdp[i+15];
		if (v<minv) minv=v;
	    } // minv will be treated as 1x

	    // New generation units offer minimum velocities other than 1x
	    if      (minv>(15*_1x))	speed_factor /= 16.0;
	    else if (minv>(11*_1x))	speed_factor /= 12.0;
	    else if (minv>(7*_1x))	speed_factor /= 8.0;
	    else if (minv>(5*_1x))	speed_factor /= 6.0;
	    else if (minv>(3*_1x))	speed_factor /= 4.0;	
	    else if (dvdplus && minv>(2*DVD_1X))
		// 2.4x is like 1x for DVD+, but it turned out that there're
		// units, most notably "DVDRW IDE1004," burning DVD+ at
		// lower speed, so I have to watch out for it...
		speed_factor /= 2.4;
	    else if (minv>=(2*_1x))
		speed_factor /= 2.0;

	    v0=(int)(speed_factor*minv + 0.5);
	    for (closesti=0,minv=0x7fffffff,i=0;i<j;i+=16)
	    {	v1=wsdp[i+12]<<24|wsdp[i+13]<<16|wsdp[i+14]<<8|wsdp[i+15];
		v=abs(v0-v1);
		if (v<minv) minv=v, closesti=i, closestv=v1;
	    } // currenti is index of descriptor with *closest* velocity

	    targetv=closestv;
	    speed_factor=0.0;

	    // Always send SET STREAMING (0xB6) unconditionally when -speed was
	    // requested, even if Page 2A / 0xAC already reports targetv: drives
	    // such as ASUS DRW-24D1ST (MT1882N) require an explicit 0xB6 with
	    // exact WSD End LBA to arm CAV/OPC tables prior to Page 05 & 0x54.
	    unsigned char pd[28];

	    memset (pd,0,sizeof(pd));	// setup "Performance Descriptor"

	    pd[0]=*(wsdp+closesti);	// copy "WRC" and other flags
	    { unsigned int wsd_end_lba =
		  ((unsigned int)wsdp[closesti+4]<<24) |
		  ((unsigned int)wsdp[closesti+5]<<16) |
		  ((unsigned int)wsdp[closesti+6]<<8)  |
		  ((unsigned int)wsdp[closesti+7]);
	      if (wsd_end_lba != 0)
	      {	  memcpy(pd+8,wsdp+closesti+4,4);
	      }
	      else
	      {	  unsigned int cap=get_2k_capacity(cmd);
		  if (cap > 0) cap -= 1;
		  pd[8]=(cap>>24)&0xFF;
		  pd[9]=(cap>>16)&0xFF;
		  pd[10]=(cap>>8)&0xFF;
		  pd[11]=cap&0xFF;
	      }
	    }
	    memcpy(pd+12,wsdp+closesti+8,4);	// copy "Read Speed"
	    memcpy(pd+20,wsdp+closesti+12,4);	// copy "Write Speed"
	    pd[18]=pd[26]=1000>>8;		// set both "Read Time" and
	    pd[19]=pd[27]=1000&0xFF;		// "Write Time" to 1000ms

	    cmd[0]=0xB6;		// SET STREAMING
	    cmd[10]=sizeof(pd);
	    cmd[11]=0;
#ifdef _WIN32
	    { LARGE_INTEGER b6_t0, b6_t1;
	      win32_qpc_now(&b6_t0);
	      err=cmd.transport (WRITE,pd,sizeof(pd));
	      win32_qpc_now(&b6_t1);
	      win32_log_setup_cmd("SET_STREAMING",cmd,pd,sizeof(pd),err,b6_t0,b6_t1);
	    }
	    if (err)
#else
	    if ((err=cmd.transport (WRITE,pd,sizeof(pd))))
#endif
		sperror ("SET STREAMING",err),
		exit (FATAL_START(errno));

	    // I pull the Page 2A in either case, because unit might
	    // have provided irrelevant information (Plextor). Not to
	    // mention cases when it simply failed to reply to GET
	    // CURRENT PERFORMANCE (Pioneer, LG).

	    unsigned int plen  = (page2A[0]<<8|page2A[1]) + 2;

	    cmd[0] = 0x5A;	// MODE SENSE
	    cmd[1] = 0x08;	// "Disable Block Descriptors"
	    cmd[2] = 0x2A;	// "Capabilities and Mechanical Status"
	    cmd[7] = plen>>8;
	    cmd[8] = plen;	// real length this time
	    cmd[9] = 0;
	    if ((err=cmd.transport(READ,page2A,plen)))
		sperror ("MODE SENSE#2A",err),
		exit(FATAL_START(errno));
	}
	else if (targetv)
	{   if (targetv!=velocity)
	    {	if (errp==0)	// check Page 2A for speed then...
		{   errp=-1; continue;   }
		if (velocity==0 || velocity>=_1x)
		{   fprintf(stderr,":-? Failed to change write speed: %d->%d\n",
					(int)velocity,targetv);
		    if (velocity<targetv)	velocity=targetv;
		}
		else
		{   fprintf(stderr,":-( Failed to change write speed: %d->%d\n",
					(int)velocity,targetv);
		    exit (FATAL_START(EINVAL));
		}
	    }
	    break;
	}
    } while (targetv);

  return targetv;
}

static int set_speed_BBh (Scsi_Command &cmd,unsigned char *page2A)
{ unsigned int   plen,hlen;
  int err;

    plen  = (page2A[0]<<8|page2A[1]) + 2;
    hlen = 8 + (page2A[6]<<8|page2A[7]);

    unsigned char * const p = page2A + hlen;

    if (plen<(hlen+32) || p[1]<(32-2))
	return -1;

    int targetv=0;
    do {
	velocity = p[28]<<8|p[29];

	if (speed_factor != 0.0)
	{ int i,j,v,v0,v1,minv,closesti,closestv=0;
	  unsigned char *wsdp=p+32;

	    j=(p[30]<<8|p[31])*4;
	    for (minv=0x7fffffff,i=0;i<j;i+=4)
	    {	v=wsdp[i+2]<<8|wsdp[i+3];
		if (v<minv) minv=v;
	    } // minv will be treated as 1x

	    v0=(int)(speed_factor*minv + 0.5);
	    for (closesti=0,minv=0x7fffffff,i=0;i<j;i+=4)
	    {	v1=wsdp[i+2]<<8|wsdp[i+3];
		v=abs(v0-v1);
		if (v<minv) minv=v, closesti=i, closestv=v1;
	    } // currenti is index of descriptor with *closest* velocity

	    targetv=closestv;
	    speed_factor=0.0;

	    if (velocity==targetv)
		break;	// already in shape, nothing to do...

	    cmd[0]=0xBB;		// SET CD SPEED
	    cmd[1]=wsdp[closesti+1];	// Rotation Control
	    cmd[2]=cmd[3]=0xff;		// Read Speed
	    cmd[4]=wsdp[closesti+2];	// Write Speed
	    cmd[5]=wsdp[closesti+3];
	    cmd[11]=0;
	    if ((err=cmd.transport()))
		sperror ("SET CD SPEED",err),
		exit (FATAL_START(errno));

	    cmd[0] = 0x5A;	// MODE SENSE
	    cmd[1] = 0x08;	// "Disable Block Descriptors"
	    cmd[2] = 0x2A;	// "Capabilities and Mechanical Status"
	    cmd[7] = plen>>8;
	    cmd[8] = plen;	// real length this time
	    cmd[9] = 0;
	    if ((err=cmd.transport(READ,page2A,plen)))
		sperror ("MODE SENSE#2A",err),
		exit(FATAL_START(errno));
	}
	else if (targetv)
	{   if (targetv!=velocity)
		fprintf (stderr,":-( Failed to change write speed: %d->%d\n",
				(int)velocity,targetv),
		exit (FATAL_START(EINVAL));
	    break;
	}
    } while (targetv);

  return targetv;
}

static int64_t perform_opc_once (Scsi_Command &cmd, const char *setup_tag)
{
    int err;
    int64_t elapsed_ms = 0;

    cmd[0] = 0x54;	// SEND OPC INFORMATION
    cmd[1] = 1;		// "Perform OPC"
    cmd[9] = 0;
    cmd.timeout(120);	// NEC units can be slooo...w
#ifdef _WIN32
    LARGE_INTEGER opc_t0, opc_t1;
    win32_qpc_now(&opc_t0);
    err = cmd.transport();
    win32_qpc_now(&opc_t1);
    win32_log_setup_cmd(setup_tag, cmd, NULL, 0, err, opc_t0, opc_t1);
    elapsed_ms = win32_qpc_delta_ms(opc_t0, opc_t1);
#else
    (void)setup_tag;
    err = cmd.transport();
#endif
    if (err) do
    {   if (err==0x20407 || err==0x20408)
	{   if ((err = wait_for_unit (cmd)))
	    {   mark_transport_abort_if_needed(cmd, err);
		exit(FATAL_START(errno ? (int)errno : ENXIO));
	    }
#ifdef _WIN32
	    win32_qpc_now(&opc_t1);
	    elapsed_ms = win32_qpc_delta_ms(opc_t0, opc_t1);
#endif
	    break;
	}
	if (err==0x17301)	// "POWER CALIBRATION AREA ALMOST FULL"
	{   fprintf (stderr,":-! WARNING: Power Calibration Area "
			    "is almost full\n");
	    break;
	}
	{ int opc_err = errno ? (int)errno : ENXIO;
	  sperror ("PERFORM OPC",err);
	  errno = opc_err;
	}
	mark_transport_abort_if_needed(cmd, err);
#ifdef _WIN32
	if (!cmd.last_io_ok())
	    exit(FATAL_START(errno ? (int)errno : ENXIO));
#endif
	if ((err > 0 && ((err & 0xF0000) == 0x60000 || (err & 0xF0000) == 0x30000)) ||
	    ((err&0x0FF00)==0x07300 && (err&0xF0000)!=0x10000))
	    exit(FATAL_START(errno ? (int)errno : ENXIO));
	/*
	 * The rest of errors are ignored, most notably observed:
	 * 0x52000, "INVALID COMMAND"		Panasonic LD-F321
	 * 0x52700, "WRITE PROTECTED"		Plextor PX-712A
	 * 0x52C00, "COMMAND SEQUENCE ERROR"	Plextor PX-716UF
	 * 0x53002, "MEDIA NOT SUPPORTED"	Toshiba TS-H542A
	 */
	return (err == 0x52C00) ? 0 : -1;
    } while (0);

    return elapsed_ms;
}

static int plusminus_pages_setup (Scsi_Command &cmd,int profile)
{ unsigned int   plen,hlen,dvddash=0,dvdplus=0;
  unsigned char  header[16],p32;
  int            err;
  class autofree page2A;

    opc_ran_before_reserve = 0;
    opc_before_reserve_ms = -1;

    switch (profile)
    {	case 0x1A:	// DVD+RW
	    p32 = 0;
	    dvdplus=1;
	    break;
	case 0x1B:	// DVD+R
	    //
	    // Even though MMC-4 draft explicitely exempts DVD+RW/+R media
	    // from those being affected by Page 05h settings, some
	    // firmwares apparently pay attention to Multi-session flag
	    // when finalizing DVD+R media. Well, we probably can't blame
	    // vendors as specification is still a work in progress, not to
	    // mention that it was published after DVD+R was introduced to
	    // the market.
	    //
	    p32 = dvd_compat?0x02:0xC0;
	    dvdplus=1;
	    break;
	case 0x13:	// DVD-RW Restricted Overwrite
	    p32 = 0xC0;	// NB! Test Write in not option here
	    dvddash = 1;
	    break;
	case 0x11:	// DVD-R Sequential
	case 0x14:	// DVD-RW Sequential
	case 0x15:	// DVD-R Dual Layer Sequential
	    p32 = 0xC0;
	    if (next_track==1) do
	    {	if (dvd_compat >= (profile==0x14?2:256))
		{   is_dao = 1,
		    fprintf (stderr,"%s: engaging DVD-%s DAO upon user request...\n",
				    ioctl_device,profile==0x14?"RW":"R");
		    break;
		}

		// Try to figure out if we have to go for DAO...
		cmd[0] = 0x46;	// GET CONFIGURATION
		cmd[1] = 2;	// ask for the only feature...
		cmd[3] = 0x21;	// the "Incremental Streaming Writable" one
		cmd[8] = 16;	// The feature should be there, right?
		cmd[9] = 0;
		if ((err=cmd.transport (READ,header,16)))
		    sperror ("GET FEATURE 21h",err),
		    exit(FATAL_START(errno));

		hlen = header[0]<<24|header[1]<<16|header[2]<<8|header[3];
		// See if Feature 21h is "current," if not, engage DAO...
		if (hlen>=12 && (header[8+2]&1)==0)
		{   is_dao = dvd_compat = 1;
		    fprintf (stderr,"%s: FEATURE 21h is not on, engaging DAO...\n",
				    ioctl_device);
		    break;
		}
	    } while (0);
	
	    if (is_dao)		p32 |=2;	// DAO

	    if (profile==0x15 || // DVD-R DL Seq has no notion of multi-session
		dvd_compat)	p32 &= 0x3F;	// Single-session

	    if (test_write)
		p32 |= 0x10;	// Test Write for debugging purposes

	    dvddash=1;
	    break;
	case 0x16:	// DVD-R Dual Layer Jump
	    p32 = 0xC0;
	    p32 |= 4;	// Jump
	    if (test_write)
		p32 |= 0x10;	// Test Write for debugging purposes

	    dvddash=1;
	    break;
	default:
	    p32 = 0;
	    break;
    }

    // Discratcher patch (2026-12-06): lock write speed via SET STREAMING (0xB6)
    // BEFORE Mode Page 0x05 setup and SEND OPC (0x54), matching ImgBurn & NativeScsi.
    page2A = pull_page2A (cmd);

    plen = (page2A[0]<<8|page2A[1]) + 2;
    hlen = 8 + (page2A[6]<<8|page2A[7]);

    unsigned char * const p = page2A + hlen;

    if (plen<(hlen+14) || p[1]<(14-2))	// no "Buffer Size Supported"
	buf_size = 512;			// bogus value
    else
    	buf_size = (p[12]<<8|p[13]);
    if (buf_size<512)			// bogus value
	buf_size = 512;

    // GET PERFORMANCE/SET STREAMING are listed as mandatory, so that
    // this is actually the most likely path...
    if (set_speed_B6h (cmd,dvdplus,page2A) >= 0)
	goto after_speed;

    if (plen<(hlen+30) || p[1]<(30-2))	// no "Current Write Speed" present
    {	if (dvddash)
	{   fprintf (stderr,":-( \"Current Write Speed\" descriptor "
			    "is not present, faking 1x...\n"),
	    velocity = _1x;
	    speed_factor = 0.0;
	}
	else
	    velocity = 0;
    }
    else do
    {	velocity = p[28]<<8|p[29];

	// Some units, most notably NEC and derivatives, were observed
	// to report CD-R descriptors...
	if (velocity < DVD_1X)			// must be bogus
	{   velocity=0;
	    break;
	}

	if (plen<(hlen+32) || p[1]<(32-2))	// no write descriptors
	    break;

	int            n = p[30]<<8|p[31],minv=1<<16;
	unsigned char *p_= p+32;
	for (;n--;p_+=4)
	{   int v=p_[2]<<8|p_[3];
	    if (v==0) continue;		// Lite-On returns zeros here...
	    if (v<_1x)			// must be bogus
		velocity=0;
	    if (v < minv)
		minv = v;
	}
	if (dvdplus && minv>2*_1x)
	    // See corresponding comment in set_speed_B6h()
	    speed_factor /= 2.4;

    } while (0);

    if (speed_factor != 0.0 &&
	(velocity==0 || set_speed_BBh (cmd,page2A)<0) )
	fprintf (stderr,":-( can't control writing velocity, "
			"-speed option is ignored\n");
after_speed:
    if (dvddash || p32)	page05_setup (cmd,profile,p32);

    { int force_opc_test = 0;
#ifdef _WIN32
      if (test_write && win32_env_flag("DISCRATCHER_GROWISOFS_FORCE_OPC"))
	  force_opc_test = 1;
#endif
      if (!dvddash || (test_write && !force_opc_test) || no_opc)
      {
#ifdef _WIN32
	  if (dvddash && win32_trace_mode() > 0)
	  {   DWORD saved_gle = GetLastError();
	      int saved_c_errno = *_errno();
	      LARGE_INTEGER qt;
	      win32_qpc_now(&qt);
	      fprintf (stderr, "[SETUP] +%" PRId64 "ms SEND_OPC_SKIPPED test_write=%d no_opc=%d\n",
		       win32_qpc_since_epoch_ms(qt), test_write, no_opc);
	      fflush (stderr);
	      *_errno() = saved_c_errno;
	      SetLastError(saved_gle);
	  }
#endif
	  return 0;
      }
    }

    // See if OPC is required...
    cmd[0] = 0x51;	// READ DISC INFORMATION
    cmd[8] = 8;
    cmd[9] = 0;
    if ((err=cmd.transport (READ,header,8)))
	sperror ("READ DISC INFORMATION",err),
	exit(FATAL_START(errno));

    if ((header[0]<<8|header[1]) <= 0x20)
    {	/* Discratcher Win64 patch 2026-12-06: log OPC phase and wait if drive reports busy/in-progress */
	fprintf (stderr,"%s: performing OPC...\n",ioctl_device);
	fflush (stderr);
	opc_before_reserve_ms = perform_opc_once(cmd, "SEND_OPC");
	if (opc_before_reserve_ms >= 0)
	    opc_ran_before_reserve = 1;
    }

    if (!dvddash)
	handle_events(cmd);

  return 0;
}

static int minus_rw_quickgrow (Scsi_Command &cmd,off64_t size)
{ unsigned char	format[12];
  unsigned int	lead_out,blocks,type;
  int		i,len,err;

    type = formats[4+4]&3;

    if (type==2 && size!=0)
    {	blocks = (unsigned int)(size/2048);
	blocks += 15, blocks &= ~15;

	lead_out = 0;
	lead_out |= formats[4+0], lead_out <<= 8;
	lead_out |= formats[4+1], lead_out <<= 8;
	lead_out |= formats[4+2], lead_out <<= 8;
	lead_out |= formats[4+3];

	if (blocks<=lead_out)	// no need to grow the session...
	    return 0;
    }

    // look for Quick Grow descriptor...
    for (i=8,len=formats[3];i<len;i+=8)
	if ((formats [4+i+4]>>2) == 0x13) break;

    if (i==len)			// no Quick Grow descriptor
    {	if (type != 2)
	    quickgrown=1;	// in reality quick formatted...
	return 0;
    }
    else
    {	blocks = 0;
	blocks |= formats[i+0], blocks <<= 8;
	blocks |= formats[i+1], blocks <<= 8;
	blocks |= formats[i+2], blocks <<= 8;
	blocks |= formats[i+3];
	if (type==2 && blocks==0)	// nowhere no grow...
	    return 0;
    }

    quickgrown=1;
    fprintf (stderr,"%s: \"Quick Grow\" session...\n",ioctl_device);

    memset (format,0,sizeof(format));
    format [1] = 2;		// "IMMED"
    format [3] = 8;		// "Length"
    format [8] = 0x13<<2;	// "Quick Grow"
    format [11] = 16;

    cmd[0] = 0x4;		// FORMAT UNIT
    cmd[1] = 0x11;
    cmd[5] = 0;
    if ((err=cmd.transport (WRITE,format,sizeof(format))))
    {	sperror ("QUICK GROW",err);
	return 1;
    }

  return wait_for_unit (cmd);
}

static int minus_r_reserve_track (Scsi_Command &cmd,off64_t size)
{ int          err;
  unsigned int blocks;

    blocks = (unsigned int)(size/2048);
    if (is_dao)	dao_blocks = blocks;
    else	blocks += 15, blocks &= ~15;

    fprintf (stderr,"%s: reserving %u blocks",ioctl_device,blocks);
    if (is_dao && !test_write && blocks<380000)
	fprintf (stderr,"\b, warning for short DAO recording"),
	poll (NULL,0,5000);
    fprintf (stderr,"\n");
			

    cmd[0] = 0x53;		// RESERVE TRACK
    cmd[5] = blocks>>24;
    cmd[6] = blocks>>16;
    cmd[7] = blocks>>8;
    cmd[8] = blocks;
    cmd[9] = 0;
#ifdef _WIN32
    { LARGE_INTEGER res_t0, res_t1;
      win32_qpc_now(&res_t0);
      err = cmd.transport ();
      win32_qpc_now(&res_t1);
      win32_log_setup_cmd("RESERVE_TRACK",cmd,NULL,0,err,res_t0,res_t1);
    }
#else
    err = cmd.transport ();
#endif
    if (err)
    {	if (err == 0x20407 || err == 0x20408)
	{   if ((err = wait_for_unit(cmd)))
	    {	int wait_errno = errno ? (int)errno : ENXIO;
		mark_transport_abort_if_needed(cmd, err);
		sperror ("RESERVE TRACK (wait)", err);
		exit(FATAL_START(wait_errno));
	    }
	    return 0;
	}
	sperror ("RESERVE TRACK",err);
	return 1;
    }

  return 0;
}

static void plus_r_dl_split (Scsi_Command &cmd,off64_t size)
{ int           err;
  unsigned int  blocks,split;
  unsigned char dvd_20[4+8];

    cmd[0] = 0xAD;	// READ DVD STRUCTURE
    cmd[7] = 0x20;	// "DVD+R Double Layer Boundary Information"
    cmd[9] = sizeof(dvd_20);
    cmd[11] = 0;
    if ((err=cmd.transport(READ,dvd_20,sizeof(dvd_20))))
    	sperror ("READ DVD+R DL BOUNDARY INFORMATION",err),
	exit (FATAL_START(errno));

    if ((dvd_20[0]<<8|dvd_20[1]) < 10) 
	fprintf (stderr,":-( insane DVD+R DL BI structure length\n"),
	exit (FATAL_START(EINVAL));

    if (dvd_20[4]&0x80)
    {	fprintf (stderr,":-? L0 Data Zone Capacity is set already\n");
	return;
    }

    split = dvd_20[8]<<24|dvd_20[9]<<16|dvd_20[10]<<8|dvd_20[11];

    blocks = (unsigned int)(size/2048);
    blocks += 15, blocks &= ~15;

    if (blocks <= split)
	fprintf (stderr,":-( more than 50%% of space will be *wasted*!\n"
			"    use single layer media for this recording\n"),
	exit (FATAL_START(EMEDIUMTYPE));

    blocks /= 16;
    blocks += 1;
    blocks /= 2;
    blocks *= 16;

    fprintf (stderr,"%s: splitting layers at %u blocks\n",
		    ioctl_device,blocks);

    memset (dvd_20,0,sizeof(dvd_20));
    dvd_20[1]  = sizeof(dvd_20)-2;
    dvd_20[8]  = blocks>>24;
    dvd_20[9]  = blocks>>16;
    dvd_20[10] = blocks>>8;
    dvd_20[11] = blocks;

    cmd[0] = 0xBF;	// SEND DVD STRUCTURE
    cmd[7] = 0x20;	// "DVD+R Double Layer Recording Information"
    cmd[9] = sizeof(dvd_20);
    cmd[11] = 0;
    cmd.timeout(180);	// Lite-on seems to fire off calibration here
    if ((err=cmd.transport(WRITE,dvd_20,sizeof(dvd_20))))
	sperror ("SEND DVD+R DOUBLE LAYER RECORDING INFORMATION",err),
	exit (FATAL_START(errno));

}

static int flush_cache (Scsi_Command &cmd, int even_sync=1)
{ int err;

    cmd[0] = 0x35;		// FLUSH CACHE
    cmd[1] = 0x02;		// "IMMED"
    cmd[9] = 0;
    if (!(err=cmd.transport()))
    {	if ((err = wait_for_unit (cmd)))
	{   mark_transport_abort_if_needed(cmd, err);
	    if (!errno) errno = ENXIO;
	    return err;
	}
    }
    else
    {	int saved_err = errno ? (int)errno : ENXIO;
	sperror ("FLUSH CACHE",err);
	mark_transport_abort_if_needed(cmd, err);
	errno = saved_err;
	if (!even_sync)
	    return err;
#ifdef _WIN32
	if (!cmd.last_io_ok())
	    return err;
#endif
	if (err > 0 && ((err & 0xF0000) == 0x60000 || (err & 0xF0000) == 0x30000))
	    return err;
    }

    if (even_sync)		// Pioneer apparently needs this,
    {				// non-IMMED FLUSH that is...
	cmd[0] = 0x35;		// FLUSH CACHE
	cmd[9] = 0;
	if (is_dao) cmd.timeout (15*60);
	if ((err=cmd.transport()))
	{   int saved_err = errno ? (int)errno : ENXIO;
	    sperror ("SYNCHRONOUS FLUSH CACHE",err);
	    mark_transport_abort_if_needed(cmd, err);
	    errno = saved_err;
	    return err;
	}
    }

  return 0;
}

//
// atexit/signal handlers
//
extern "C"
void no_r_finalize ()
{   while (media_written)
    { Scsi_Command cmd(ioctl_handle);

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache (cmd))	break;

	pioneer_stop (cmd);

	media_written = 0;
	errno = EINTR;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void plus_rw_finalize ()
{ int saved_errno = errno;

    sigs_mask(SIGS_BLOCK);
    while (media_written)
    { Scsi_Command cmd(ioctl_handle);
      int err;

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache (cmd))	break;

	if (!dvd_compat)
	{   fprintf (stderr,"%s: stopping de-icing\n",ioctl_device);
	    cmd[0] = 0x5B;	// CLOSE TRACK/SESSION
	    cmd[1] = 0x01;	// "IMMED"
	    cmd[2] = 0;		// "Stop De-Icing"
	    cmd[9] = 0;
	    if ((err=cmd.transport()))
		sperror ("STOP DE-ICING",err);

	    if (wait_for_unit (cmd)) break;
	}

	fprintf (stderr,"%s: writing lead-out\n",ioctl_device);
	cmd[0] = 0x5B;		// CLOSE TRACK/SESSION
	cmd[1] = 0x01;		// "IMMED"
	cmd[2] = 0x02;		// "Close session"
	cmd[9] = 0;
	if ((err=cmd.transport()))
	    sperror ("CLOSE SESSION",err);

	if (wait_for_unit (cmd)) break;
 
	media_written = 0;
	next_wr_addr = 0;

	if (do_reload && media_reload())
	    perror (":-( unable to reload tray");// not actually reached

	errno = saved_errno;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void bd_re_finalize ()
{ int saved_errno = errno;

    sigs_mask(SIGS_BLOCK);
    while (media_written)
    { Scsi_Command cmd(ioctl_handle);

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache (cmd))	break;

	media_written = 0;
	next_wr_addr = 0;

	if (do_reload && media_reload())
	    perror (":-( unable to reload tray");// not actually reached

	errno = saved_errno;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void plus_r_finalize ()
{ int saved_errno = errno;

    sigs_mask(SIGS_BLOCK);
    while (media_written)
    { Scsi_Command cmd(ioctl_handle);
      int          mode,err;

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache(cmd))	break;

	fprintf (stderr,"%s: closing track\n",ioctl_device);
	cmd[0] = 0x5B;		// CLOSE TRACK/SESSION
	cmd[1] = 0x01;		// "IMMED"
	cmd[2] = 0x01;		// "Close Track"
	cmd[4] = next_track>>8;
	cmd[5] = next_track;
	cmd[9] = 0;
	if ((err=cmd.transport()))
	    sperror ("CLOSE TRACK",err), saved_errno = errno;

	if (wait_for_unit (cmd)) break;

	if (dvd_compat)
	    // HP dvd520n insists on "finalize with minimum radius"
	    // with DVD+R DL ---------------vv
	    mode = ((mmc_profile&0xFFFF)==0x2B)?0x05:0x06,
	    fprintf (stderr,"%s: closing disc\n",ioctl_device);
	else
	    mode = 0x02,
	    fprintf (stderr,"%s: closing session\n",ioctl_device);

	while (1)	// Pioneer DVR-K04RA
	{   cmd[0] = 0x5B;		// CLOSE TRACK/SESSION
	    cmd[1] = 0x01;		// "IMMED"
	    cmd[2] = mode;		// "Close session"
	    cmd[9] = 0;
	    err = cmd.transport();
	    if (err == 0x20407)		// "OP IN PROGRESS"
	    {	poll (NULL,0,stdnap);
		continue;
	    }
	    else if (err)
		sperror (dvd_compat?"CLOSE DISC":"CLOSE SESSION",err),
		saved_errno = errno;
	    break;
	}

	if (wait_for_unit (cmd)) break;
 
	media_written = 0;

	if (do_reload && media_reload())
	    perror (":-( unable to reload tray");// not actually reached

	errno = saved_errno;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void minus_rw_finalize ()
{ int saved_errno = errno;

    sigs_mask(SIGS_BLOCK);
    while (media_written)
    { Scsi_Command cmd(ioctl_handle);
      int err;

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache(cmd))	break;

	if (quickgrown)
	{   fprintf (stderr,"%s: writing lead-out\n",ioctl_device);
	    cmd[0] = 0x5B;		// CLOSE TRACK/SESSION
	    cmd[1] = 0x01;		// "IMMED"
	    cmd[2] = 0x02;		// "Close Session"
	    cmd[9] = 0;
	    if ((err=cmd.transport()))
		sperror ("CLOSE SESSION",err), saved_errno = errno;

	    if (wait_for_unit (cmd)) break;

	    quickgrown=0;
	}

	media_written = 0;
	next_wr_addr = 0;

	if (do_reload)
	{   if (media_reload())
		perror (":-( unable to reload tray");// not actually reached
	}
	else return;	// Restricted Overwrite is just ugly!

	errno = saved_errno;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void minus_r_finalize ()
{ int saved_errno = errno;

    sigs_mask(SIGS_BLOCK);
    while (media_written)
    { Scsi_Command cmd(ioctl_handle);
      int err;

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache(cmd,!is_dao))	break;

	if (!is_dao)
	{   fprintf (stderr,"%s: updating RMA\n",ioctl_device);
	    cmd[0] = 0x5B;	// CLOSE TRACK/SESSION
	    cmd[1] = 0x01;	// "IMMED"
	    cmd[2] = 0x01;	// "Close Track"
	    cmd[4] = next_track>>8;
	    cmd[5] = next_track;
	    cmd[9] = 0;
	    if ((err=cmd.transport()))
		sperror ("CLOSE TRACK",err), saved_errno = errno;

	    if (wait_for_unit (cmd)) break;

	    fprintf (stderr,"%s: closing %s\n",ioctl_device,
			    dvd_compat?"disc":"session");

	    while (1)	// Pioneer DVR-K04RA
	    {	cmd[0] = 0x5B;	// CLOSE TRACK/SESSION
		cmd[1] = 0x01;	// "IMMED"
		cmd[2] = 0x02;	// "Close Session"
		cmd[9] = 0;
		err = cmd.transport();
		if (err == 0x20407)		// "OP IN PROGRESS"
		{   poll (NULL,0,stdnap);
		    continue;
		}
		else if (err)
		    sperror (dvd_compat?"CLOSE DISC":"CLOSE SESSION",err),
		    saved_errno = errno;
		break;
	    }

	    if (wait_for_unit (cmd)) break;
	}
 
	media_written = 0;

	if (do_reload && media_reload())
	    perror (":-( unable to reload tray");// not actually reached

	errno = saved_errno;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void bd_r_finalize ()
{ int saved_errno = errno;

    sigs_mask(SIGS_BLOCK);
    while (media_written)
    { Scsi_Command  cmd(ioctl_handle);
      int           err;

	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache(cmd))	break;

	fprintf (stderr,"%s: closing track\n",ioctl_device);
	cmd[0] = 0x5B;		// CLOSE TRACK/SESSION
	cmd[1] = 0x01;		// "IMMED"
	cmd[2] = 0x01;		// "Close Track"
	cmd[4] = next_track>>8;
	cmd[5] = next_track;
	cmd[9] = 0;
	if ((err=cmd.transport()))
	    sperror ("CLOSE TRACK",err), saved_errno = errno;

	if (wait_for_unit (cmd)) break;

	if (!bdr_plus_pow)
	{   fprintf (stderr,"%s: closing session\n",ioctl_device);
	    while (1)	// Pioneer DVR-K04RA
	    {	cmd[0] = 0x5B;		// CLOSE TRACK/SESSION
		cmd[1] = 0x01;		// "IMMED"
		cmd[2] = 0x02;		// "Close session"
		cmd[9] = 0;
		err = cmd.transport();
		if (err == 0x20407)		// "OP IN PROGRESS"
		{   poll (NULL,0,stdnap);
		    continue;
		}
		else if (err)
		    sperror ("CLOSE SESSION",err), saved_errno = errno;
		break;
	    }

	    if (wait_for_unit (cmd)) break;
 	}
 
	media_written = 0;

	if (do_reload && media_reload())
	    perror (":-( unable to reload tray");// not actually reached

	errno = saved_errno;
    }
    if (media_written && !errno) errno = ENXIO;
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (errno);
}

extern "C"
void ram_reload ()
{ int saved_errno = errno;
    sigs_mask(SIGS_BLOCK);
    if (media_written && do_reload) media_reload();
    ensure_door_unlocked();
#ifdef _WIN32
    win32_finalize_release_locks();
#endif
    _exit (saved_errno);
}

//
// poor_mans_setup takes care of a lot of things.
// It's invoked right before first write and if necessary/applicable
// prepares Page 05, reserves track, sets up atexit and signal handlers.
//

typedef ssize_t (*pwrite64_t)(int,const void *,size_t,off64_t);

extern "C"
pwrite64_t poor_mans_setup (void *fd,off64_t leadout)
{ Scsi_Command cmd(ioctl_handle=fd);
  int err,profile=mmc_profile&0xFFFF;

    // We might have loaded media ourselves, in which case we
    // should lock the door...
    cmd[0] = 0x1E;  // PREVENT/ALLOW MEDIA REMOVAL
    cmd[4] = 1;     // "Prevent"
    cmd[5] = 0;
    if ((err=cmd.transport ()))
	sperror ("PREVENT MEDIA REMOVAL",err),
	exit (FATAL_START(errno));
    door_locked = 1;
    atexit (early_exit_unlock_atexit);
    atsignals (early_signal_unlock);

    // Best-effort initial SYNCHRONIZE CACHE (0x35) to clear stale drive pipeline
    // state right after locking, matching ImgBurn and NativeScsi.
    cmd[0] = 0x35;  // SYNCHRONIZE CACHE
    cmd[9] = 0;
    cmd.timeout(30);
    (void)cmd.transport();

    handle_events(cmd);

    // This actually belongs in get_mmc_profile, but the trouble
    // is that Mac OS X does not implement ReadCapacity method and
    // therefore we have to do it here, after we went exclusive...
    if (!(mmc_profile&0x10000))	// non-blank media
    { unsigned char c[8];

	cmd[0] = 0x25;	// READ CAPACITY
	cmd[9] = 0;
	if (!cmd.transport (READ,c,sizeof(c)))
	    cap2kstart = c[0]<<24|c[1]<<16|c[2]<<8|c[3];
    }

    switch (profile)
    {	case 0x1A:	// DVD+RW
	    switch (disc_info[7]&3)	// Background formatting
	    {	case 0:	// blank
			plus_rw_format (cmd);
			break;
		case 1:	// suspended
			plus_rw_restart_format (cmd,leadout);
			break;
		case 2:	// in progress
		case 3: // complete
			break;
	    }

	    plusminus_pages_setup (cmd,profile);
	    atexit (plus_rw_finalize);
	    atsignals (plus_rw_finalize);
	    break;
	case 0x1B:	// DVD+R
	case 0x2B:	// DVD+R Double Layer
	    plusminus_pages_setup(cmd,profile);
	    if (profile==0x2B && next_track==1 && dvd_compat && leadout)
		plus_r_dl_split (cmd,leadout);
	    atexit (plus_r_finalize);
	    if (next_wr_addr)
	    {	atsignals (no_r_finalize);
		next_wr_addr=(unsigned int)-1;
	    }
	    else atsignals (plus_r_finalize);
	    break;
	case 0x13:	// DVD-RW Restricted Overwrite
	    plusminus_pages_setup (cmd,profile);
	    //
	    // A side note. Quick Grow can't be performed earlier,
	    // as then reading is not possible.
	    //
	    minus_rw_quickgrow (cmd,leadout);
	    atexit (minus_rw_finalize);
	    atsignals (minus_rw_finalize);
	    break;
	case 0x11:	// DVD-R Sequential
	case 0x14:	// DVD-RW Sequential
	case 0x15:	// DVD-R Dual Layer Sequential
	    plusminus_pages_setup (cmd,profile);
	    if ((profile==0x15) && leadout)
	    {	unsigned char dvd_10[4+16];
		unsigned int layer_size,data_size=(unsigned int)(leadout/2048);

		cmd[0] = 0xAD;	// READ DVD STRUCTURE
		cmd[7] = 0x10;
		cmd[9] = sizeof(dvd_10);
		cmd[11] = 0;
		if ((err=cmd.transport(READ,dvd_10,sizeof(dvd_10))))
		    sperror("READ DVD STRUCTURE #10h",err),
		    exit(FATAL_START(errno));

		layer_size  = dvd_10[4+13]<<16,
		layer_size |= dvd_10[4+14]<<8,
		layer_size |= dvd_10[4+15];

		if (data_size <= layer_size)
		    fprintf (stderr,":-( more than 50%% of space will be *wasted*!\n"
				    "    use single layer media for this recording\n"),
		    exit(FATAL_START(EMEDIUMTYPE)); 
	    }
	    if (is_dao && leadout)
	    {	int res_err = minus_r_reserve_track(cmd,leadout);
		if (res_err == 0)
		{   if (opc_ran_before_reserve &&
			opc_before_reserve_ms >= 0 &&
			opc_before_reserve_ms < 1000)
			(void)perform_opc_once(cmd, "SEND_OPC_POST_RESERVE");

		    unsigned char init_bcap[12];
		    cmd[0] = 0x5C;	// READ BUFFER CAPACITY
		    cmd[8] = sizeof(init_bcap);
		    cmd[9] = 0;
		    (void)cmd.transport(READ, init_bcap, sizeof(init_bcap));
		}
	    }
	    atexit (minus_r_finalize);
	    if (next_wr_addr)
	    {	atsignals (no_r_finalize);
		next_wr_addr=(unsigned int)-1;
	    }
	    else atsignals (minus_r_finalize);
	    break;
	case 0x12:	// DVD-RAM
	    // exclusively for speed settings...
	    plusminus_pages_setup (cmd,profile);
	    atexit (ram_reload);
	    atsignals (ram_reload);
	    break;
	case 0x41:	// BD-R SRM
	    if ((disc_info[2]&3) == 0)	// blank
		bd_r_format (cmd);
	    // exclusively for speed settings...
	    plusminus_pages_setup (cmd,profile);
	    atexit (bd_r_finalize);
	    if (next_wr_addr)
	    {	atsignals (no_r_finalize);
		next_wr_addr=(unsigned int)-1;
	    }
	    else atsignals (bd_r_finalize);
	    break;
	case 0x43:	// BR-RE
	    if ((disc_info[2]&3) == 0)	// blank
		bd_re_format (cmd);
	    // exclusively for speed settings...
	    plusminus_pages_setup (cmd,profile);
	    atexit(bd_re_finalize);
	    atsignals(bd_re_finalize);
	    break;
	case 0x42:	// BD-R RRM is not supported yet...
	case 0x16:	// DVD-R Dual Layer Jump not supported for reasons
			// discussed at web-page...
	default:
	    fprintf (stderr,":-( mounted media[%X] is not supported\n",profile),
	    exit(FATAL_START(EMEDIUMTYPE));
	    break;
    }

    if (velocity)
	fprintf (stderr,"%s: \"Current Write Speed\" is %.1fx%dKBps.\n",
			ioctl_device,velocity/(double)_1x,_1x);

    if (next_wr_addr==(unsigned int)-1) do
    { unsigned char track[32];

	next_wr_addr = 0;

	cmd[0] = 0x52;	// READ TRACK INFORMATION
	cmd[1] = 1;
	cmd[4] = next_track>>8;
	cmd[5] = next_track&0xFF;	// last track, set up earlier
	cmd[8] = sizeof(track);
	cmd[9] = 0;
	if (cmd.transport (READ,track,sizeof(track)))
	    break;

	if (track[7]&1)	// NWA_V
	{   next_wr_addr  = track[12]<<24;
	    next_wr_addr |= track[13]<<16;
	    next_wr_addr |= track[14]<<8;
	    next_wr_addr |= track[15];
	}

	if (next_wr_addr != // track start
	    (unsigned int)(track[8]<<24|track[9]<<16|track[10]<<8|track[11]))
	    fprintf (stderr,":-? resuming track#%d from LBA#%d\n",
			    next_track,next_wr_addr);

    } while (0);
    else next_wr_addr = 0;

  return poor_mans_pwrite64;
}

extern "C"
int poor_man_rewritable (void *fd, void *buf)
{ Scsi_Command	cmd(fd);
  int		err,profile=mmc_profile&0xFFFF;

    if (profile!=0x13 &&	// not DVD-RW Restricted Overwrite
	profile!=0x12 &&	// nor DVD-RAM
	profile!=0x1A &&	// nor DVD+RW
	profile!=0x2A &&	// nor DVD+RW Double Layer
	!(profile==0x41 && bdr_plus_pow) && // nor BD-R SRM+POW
	profile!=0x42 &&	// nor BD-R RRM
	profile!=0x43)		// nor BD-RE
	return 0;

    if (profile==0x13)		// DVD-RW Restricted Overwrite
    {	// Yet another restriction of Restricted Overwrite mode?
	// Pioneer DVR-x05 can't read a bit otherwise...
	do_reload=0;
	minus_rw_finalize ();	// with do_reload==0!
	do_reload=1;
    }
    else if (profile==0x1A ||		// DVD+RW
	     profile==0x2A ||		// DVD+RW Double Layer
	     (profile&=0xF0)==0x40)	// BD-R[E]
    {	fprintf (stderr,"%s: flushing cache\n",ioctl_device);
	if (flush_cache(cmd))	exit (errno);
    }

    cmd[0] = 0x28;	// READ(10)
    cmd[5] = 16;	// LBA#16, volume descriptor set
    cmd[8] = 16;	// 32KB
    cmd[9] = 0;
    if ((err=cmd.transport (READ,buf,16*2048)))
	sperror ("READ@LBA=10h",err),
	exit(errno);

  return 1;
}
