package main

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

const (
	rpmsgCtrl         = "/dev/rpmsg_ctrl2"
	rpmsgCreateEpt    = 0x4028b501
	imeiConf          = "/etc/imei.conf"
	nvItemIMEI        = 550
	diagNvRead        = 0x26
	diagNvWrite       = 0x27
	diagSpc           = 0x41
)

type rpmsgEptInfo struct {
	Name [32]byte
	Src  uint32
	Dst  uint32
}

func main() {
	cmd := ""
	if len(os.Args) > 1 {
		cmd = os.Args[1]
	}
	switch cmd {
	case "ftm-test":
		if err := ftmWriteSame(); err != nil {
			fmt.Fprintf(os.Stderr, "%v\n", err)
			os.Exit(1)
		}
	case "persist":
		if err := persistIMEI(); err != nil {
			fmt.Fprintf(os.Stderr, "%v\n", err)
			os.Exit(1)
		}
	case "read":
		imei, err := readIMEI()
		if err != nil {
			fmt.Fprintf(os.Stderr, "%v\n", err)
			os.Exit(1)
		}
		fmt.Println(imei)
	case "save":
		imei := ""
		if len(os.Args) > 2 {
			imei = strings.TrimSpace(os.Args[2])
		} else if b, err := os.ReadFile(imeiConf); err == nil {
			imei = strings.TrimSpace(string(b))
		}
		if len(imei) != 15 || strings.IndexFunc(imei, func(r rune) bool { return r < '0' || r > '9' }) >= 0 {
			fmt.Fprintf(os.Stderr, "用法: imeitool save <15位IMEI>\n  或把 IMEI 写入 %s 后执行 imeitool save\n", imeiConf)
			os.Exit(2)
		}
		if err := saveIMEI(imei); err != nil {
			fmt.Fprintf(os.Stderr, "%v\n", err)
			os.Exit(1)
		}
		fmt.Println(imei)
	default:
		fmt.Fprintf(os.Stderr, "imeitool - 读取或写入基带 IMEI\n\n用法:\n  imeitool read\n  imeitool save <15位IMEI>\n")
		os.Exit(2)
	}
}

func persistIMEI() error {
	fd, err := openDiag()
	if err != nil {
		return err
	}
	defer fd.Close()
	spcUnlock(fd)
	data, err := nvRead(fd, nvItemIMEI)
	if err != nil {
		return err
	}
	imei, _ := nv550ToIMEI(data)
	fmt.Fprintf(os.Stderr, "当前 RAM IMEI: %s\n", orNA(imei))
	payload := data[:9]
	if err := efsHello(fd); err != nil {
		return err
	}
	paths := []string{"/nvm/num/550", "/nvm/num/00550", "/nv/item_files/modem/uim/imei"}
	for _, path := range paths {
		st, err := efsStat(fd, path)
		if err != nil {
			fmt.Printf("STAT %s %v\n", path, err)
		} else {
			fmt.Printf("STAT %s %s\n", path, hexBytes(st))
		}
		for _, oflag := range []uint32{2, 0x41, 0x301} {
			err := efsPut(fd, path, payload, oflag)
			fmt.Printf("PUT %s oflag=0x%x %v\n", path, oflag, err)
			if err == nil {
				break
			}
		}
	}
	if err := efsSync(fd); err != nil {
		fmt.Printf("SYNC %v\n", err)
	}
	return nil
}

func ftmWriteSame() error {
	fd, err := openDiag()
	if err != nil {
		return err
	}
	defer fd.Close()
	imei, err := readIMEIFrom(fd)
	if err != nil {
		return err
	}
	fmt.Fprintf(os.Stderr, "当前 IMEI: %s\n", imei)
	resp, err := diagCmd(fd, []byte{0x29, 0x03}, 3*time.Second)
	fmt.Printf("FTM %s %v\n", hexBytes(resp), err)
	spcUnlock(fd)
	if err := nvWrite(fd, nvItemIMEI, imeiToNV550(imei)); err != nil {
		fmt.Printf("NV写 %v\n", err)
	} else {
		fmt.Printf("NV写 完成\n")
	}
	if err := efsSync(fd); err != nil {
		fmt.Printf("SYNC %v\n", err)
	}
	resp, err = diagCmd(fd, []byte{0x29, 0x04}, 3*time.Second)
	fmt.Printf("ONLINE %s %v\n", hexBytes(resp), err)
	return nil
}

func readIMEIFrom(fd *os.File) (string, error) {
	data, err := nvRead(fd, nvItemIMEI)
	if err != nil {
		return "", err
	}
	imei, ok := nv550ToIMEI(data)
	if !ok {
		return "", fmt.Errorf("无法解析 NV 550")
	}
	return imei, nil
}

func readIMEI() (string, error) {
	fd, err := openDiag()
	if err != nil {
		return "", err
	}
	defer fd.Close()
	data, err := nvRead(fd, nvItemIMEI)
	if err != nil {
		return "", err
	}
	imei, ok := nv550ToIMEI(data)
	if !ok {
		return "", fmt.Errorf("无法解析 NV 550")
	}
	return imei, nil
}

func saveIMEI(imei string) error {
	fd, err := openDiag()
	if err != nil {
		return err
	}
	curData, err := nvRead(fd, nvItemIMEI)
	if err != nil {
		fd.Close()
		return err
	}
	cur, _ := nv550ToIMEI(curData)
	fmt.Fprintf(os.Stderr, "当前 IMEI: %s\n", orNA(cur))
	wrote := false
	if cur == imei && os.Getenv("IMEITOOL_FORCE") != "1" {
		fmt.Fprintf(os.Stderr, "IMEI 已一致，不重复写入。\n")
	} else {
		spcUnlock(fd)
		fmt.Fprintf(os.Stderr, "正在写入 IMEI %s ...\n", imei)
		if err := nvWrite(fd, nvItemIMEI, imeiToNV550(imei)); err != nil {
			fd.Close()
			return err
		}
		gotData, err := nvRead(fd, nvItemIMEI)
		if err != nil {
			fd.Close()
			return err
		}
		got, _ := nv550ToIMEI(gotData)
		if got != imei {
			fd.Close()
			return fmt.Errorf("写后校验失败，读回 %s", orNA(got))
		}
		fmt.Fprintf(os.Stderr, "NV 写入已校验。\n")
		wrote = true
	}
	fd.Close()
	if err := os.WriteFile(imeiConf, []byte(imei+"\n"), 0644); err != nil {
		return fmt.Errorf("写入 %s: %w", imeiConf, err)
	}
	fmt.Fprintf(os.Stderr, "已保存到 %s，开机后会重新写入。\n", imeiConf)
	if wrote {
		restartModemManager()
	}
	fmt.Fprintf(os.Stderr, "完成。当前 IMEI 为 %s\n", imei)
	return nil
}

func orNA(s string) string {
	if s == "" {
		return "N/A"
	}
	return s
}

func openDiag() (*os.File, error) {
	before := rpmsgNodes()
	ctrl, err := os.OpenFile(rpmsgCtrl, os.O_RDWR, 0)
	if err != nil {
		return nil, fmt.Errorf("打开 %s: %w", rpmsgCtrl, err)
	}
	info := rpmsgEptInfo{Src: 0xFFFFFFFF, Dst: 0xFFFFFFFF}
	copy(info.Name[:], "DIAG")
	_, _, errno := syscall.Syscall(syscall.SYS_IOCTL, ctrl.Fd(), uintptr(rpmsgCreateEpt), uintptr(unsafe.Pointer(&info)))
	ctrl.Close()
	if errno != 0 {
		return nil, fmt.Errorf("创建 DIAG 端点: %w", errno)
	}
	var dev string
	for i := 0; i < 20; i++ {
		for n := range rpmsgNodes() {
			if !before[n] {
				dev = n
			}
		}
		if dev != "" {
			break
		}
		time.Sleep(300 * time.Millisecond)
	}
	if dev == "" {
		return nil, fmt.Errorf("未出现新的 rpmsg 端点")
	}
	fd, err := os.OpenFile(dev, os.O_RDWR, 0)
	if err != nil {
		return nil, fmt.Errorf("打开 %s: %w", dev, err)
	}
	_ = fd.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
	buf := make([]byte, 4096)
	for {
		if _, err := fd.Read(buf); err != nil {
			break
		}
	}
	return fd, nil
}

func rpmsgNodes() map[string]bool {
	matches, _ := filepath.Glob("/dev/rpmsg[0-9]*")
	sort.Slice(matches, func(i, j int) bool {
		return rpmsgNum(matches[i]) < rpmsgNum(matches[j])
	})
	out := make(map[string]bool, len(matches))
	for _, m := range matches {
		base := filepath.Base(m)
		if strings.Contains(base, "ctrl") {
			continue
		}
		out[m] = true
	}
	return out
}

func rpmsgNum(path string) int {
	base := filepath.Base(path)
	n, _ := strconv.Atoi(strings.TrimPrefix(base, "rpmsg"))
	return n
}

func diagCmd(fd *os.File, pkt []byte, timeout time.Duration) ([]byte, error) {
	if _, err := fd.Write(pkt); err != nil {
		return nil, err
	}
	deadline := time.Now().Add(timeout)
	buf := make([]byte, 8192)
	for {
		left := time.Until(deadline)
		if left <= 0 {
			return nil, fmt.Errorf("超时")
		}
		_ = fd.SetReadDeadline(time.Now().Add(left))
		n, err := fd.Read(buf)
		if err != nil {
			return nil, err
		}
		resp := append([]byte(nil), buf[:n]...)
		if len(resp) > 1 && resp[0] != pkt[0] && resp[1] == pkt[0] {
			resp = resp[1:]
		}
		if len(resp) == 0 || resp[0] != pkt[0] {
			continue
		}
		if pkt[0] == 0x4B && len(pkt) >= 4 && len(resp) >= 4 {
			want := int(pkt[2]) | int(pkt[3])<<8
			got := int(resp[2]) | int(resp[3])<<8
			if got != want {
				continue
			}
		}
		// rpmsg 有时会把刚写出去的请求原样读回，继续等基带的真正应答。
		if len(resp) <= len(pkt) && bytes.Equal(resp, pkt[:len(resp)]) {
			continue
		}
		if len(resp) >= 4 && resp[len(resp)-1] == 0x7e {
			resp = resp[:len(resp)-3]
		}
		return resp, nil
	}
}

func putU16(b []byte, v int) {
	b[0] = byte(v)
	b[1] = byte(v >> 8)
}

func putU32(b []byte, v uint32) {
	b[0] = byte(v)
	b[1] = byte(v >> 8)
	b[2] = byte(v >> 16)
	b[3] = byte(v >> 24)
}

func u32(b []byte) uint32 {
	return uint32(b[0]) | uint32(b[1])<<8 | uint32(b[2])<<16 | uint32(b[3])<<24
}

func efsHeader(subcmd int) []byte {
	b := []byte{0x4B, 0x13, 0, 0}
	putU16(b[2:], subcmd)
	return b
}

func efsHello(fd *os.File) error {
	pkt := append(efsHeader(0), make([]byte, 28)...)
	putU32(pkt[4:], 0x100)
	putU32(pkt[8:], 0x10)
	putU32(pkt[12:], 0x100)
	putU32(pkt[16:], 0x10)
	putU32(pkt[20:], 1)
	putU32(pkt[24:], 1)
	putU32(pkt[28:], 0xFFFFFFFF)
	resp, err := diagCmd(fd, pkt, 3*time.Second)
	if err != nil {
		return fmt.Errorf("EFS HELLO: %w", err)
	}
	fmt.Printf("HELLO %s\n", hexBytes(resp))
	return nil
}

func efsSync(fd *os.File) error {
	pkt := append(efsHeader(26), 0, 0, 0, 0)
	resp, err := diagCmd(fd, pkt, 3*time.Second)
	if err != nil {
		return err
	}
	fmt.Printf("SYNC %s\n", hexBytes(resp))
	return nil
}

func efsStat(fd *os.File, path string) ([]byte, error) {
	pkt := append(efsHeader(15), path...)
	pkt = append(pkt, 0)
	return diagCmd(fd, pkt, 3*time.Second)
}

func efsPut(fd *os.File, path string, data []byte, oflag uint32) error {
	pkt := append(efsHeader(2), 0, 0, 0, 0, 0, 0, 0, 0)
	putU32(pkt[4:], oflag)
	putU32(pkt[8:], 0644)
	pkt = append(pkt, path...)
	pkt = append(pkt, 0)
	resp, err := diagCmd(fd, pkt, 3*time.Second)
	if err != nil {
		return fmt.Errorf("打开超时: %w", err)
	}
	if len(resp) < 12 {
		return fmt.Errorf("打开响应过短 %s", hexBytes(resp))
	}
	fdnum := u32(resp[4:8])
	errno := u32(resp[8:12])
	if errno != 0 || fdnum > 64 {
		return fmt.Errorf("打开失败 fd=%d err=%d len=%d %s", fdnum, errno, len(resp), hexBytes(resp))
	}
	wp := append(efsHeader(5), 0, 0, 0, 0, 0, 0, 0, 0)
	putU32(wp[4:], fdnum)
	putU32(wp[8:], 0)
	wp = append(wp, data...)
	wr, err := diagCmd(fd, wp, 3*time.Second)
	cp := append(efsHeader(3), 0, 0, 0, 0)
	putU32(cp[4:], fdnum)
	_, _ = diagCmd(fd, cp, 2*time.Second)
	if err != nil {
		return fmt.Errorf("写入超时: %w", err)
	}
	if len(wr) >= 12 && u32(wr[8:12]) != 0 && u32(wr[4:8]) == 0 {
		return fmt.Errorf("写入失败 %s", hexBytes(wr[:16]))
	}
	fmt.Printf("WRITE %s\n", hexBytes(wr))
	return nil
}

func hexBytes(b []byte) string {
	if len(b) > 48 {
		b = b[:48]
	}
	s := make([]byte, 0, len(b)*2)
	const hexd = "0123456789abcdef"
	for _, c := range b {
		s = append(s, hexd[c>>4], hexd[c&0x0f])
	}
	return string(s)
}

func nvRead(fd *os.File, item int) ([]byte, error) {
	pkt := make([]byte, 133)
	pkt[0] = diagNvRead
	pkt[1] = byte(item)
	pkt[2] = byte(item >> 8)
	resp, err := diagCmd(fd, pkt, 5*time.Second)
	if err != nil {
		return nil, fmt.Errorf("读 NV %d: %w", item, err)
	}
	if len(resp) >= 2 && resp[0] != diagNvRead && resp[1] == diagNvRead {
		resp = resp[1:]
	}
	if len(resp) < 133 {
		return nil, fmt.Errorf("读 NV %d: 响应过短 (%d)", item, len(resp))
	}
	status := int(resp[131]) | int(resp[132])<<8
	if resp[0] != diagNvRead || status != 0 {
		return nil, fmt.Errorf("读 NV %d 失败: cmd=0x%02x status=%d", item, resp[0], status)
	}
	out := make([]byte, 128)
	copy(out, resp[3:131])
	return out, nil
}

func nvWrite(fd *os.File, item int, data []byte) error {
	pkt := make([]byte, 133)
	pkt[0] = diagNvWrite
	pkt[1] = byte(item)
	pkt[2] = byte(item >> 8)
	copy(pkt[3:131], data)
	resp, err := diagCmd(fd, pkt, 5*time.Second)
	if err != nil {
		return fmt.Errorf("写 NV %d: %w", item, err)
	}
	if len(resp) >= 2 && resp[0] != diagNvWrite && resp[1] == diagNvWrite {
		resp = resp[1:]
	}
	if len(resp) < 133 {
		return fmt.Errorf("写 NV %d: 响应过短 (%d)", item, len(resp))
	}
	status := int(resp[131]) | int(resp[132])<<8
	if resp[0] != diagNvWrite || status != 0 {
		return fmt.Errorf("写 NV %d 失败: cmd=0x%02x status=%d", item, resp[0], status)
	}
	return nil
}

func spcUnlock(fd *os.File) {
	pkt := make([]byte, 8)
	pkt[0] = diagSpc
	copy(pkt[1:], "000000")
	resp, err := diagCmd(fd, pkt, 5*time.Second)
	if err != nil || len(resp) < 2 || resp[1] != 1 {
		fmt.Fprintf(os.Stderr, "SPC 解锁未确认，继续尝试写入。\n")
	}
}

func imeiToNV550(imei string) []byte {
	d := imei
	nv := []byte{0x08, byte((d[0]-'0')<<4) | 0x0A}
	for i := 0; i < 7; i++ {
		nv = append(nv, byte((d[2+i*2]-'0')<<4)|byte(d[1+i*2]-'0'))
	}
	return nv
}

func nv550ToIMEI(nv []byte) (string, bool) {
	if len(nv) < 9 || nv[0] != 0x08 {
		return "", false
	}
	var b strings.Builder
	b.WriteByte('0' + (nv[1] >> 4))
	for i := 2; i <= 8; i++ {
		b.WriteByte('0' + (nv[i] & 0x0F))
		b.WriteByte('0' + (nv[i] >> 4))
	}
	s := b.String()
	if len(s) < 15 {
		return "", false
	}
	return s[:15], true
}

func restartModemManager() {
	script := "/etc/init.d/modemmanager"
	if _, err := os.Stat(script); err == nil {
		fmt.Fprintf(os.Stderr, "正在重启 ModemManager...\n")
		_ = exec.Command(script, "restart").Run()
		return
	}
	if exec.Command("systemctl", "is-active", "--quiet", "ModemManager").Run() == nil {
		fmt.Fprintf(os.Stderr, "正在重启 ModemManager...\n")
		_ = exec.Command("systemctl", "restart", "ModemManager").Run()
	}
}
