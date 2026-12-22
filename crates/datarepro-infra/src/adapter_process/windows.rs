//! 仅管理本次调用的匿名作业。先挂起、加入作业，再恢复入口线程。
use std::{
    io,
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{
            GetProcessIdOfThread, OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED,
            THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
        },
    },
};

pub(super) struct Tree(OwnedHandle);

// SAFETY: 调用者转交新建且需用 CloseHandle 释放的独占句柄。
unsafe fn own(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

impl Tree {
    fn new() -> io::Result<Self> {
        // SAFETY: 空名称和默认安全属性。结构和长度对应 ExtendedLimitInformation。
        unsafe {
            let job = own(CreateJobObjectW(ptr::null(), ptr::null()))?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::addr_of!(limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(job))
        }
    }

    pub(super) fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        let tree = Self::new()?;
        let mut child = command
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .spawn()?;
        if let Err(e) = tree.attach(&child) {
            let _ = child.kill();
            drop(tree);
            let _ = child.wait();
            return Err(e);
        }
        Ok((child, tree))
    }

    fn attach(&self, child: &Child) -> io::Result<()> {
        // SAFETY: 句柄在整个调用期间有效。快照只用于找出刚创建的挂起线程；
        // 获取句柄后再次检查所属进程，绝不通过快照枚举并终止其他进程。
        unsafe {
            if AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
            let snapshot = own(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0))?;
            let mut entry = THREADENTRY32 {
                dwSize: size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut found = Thread32First(snapshot.as_raw_handle(), &mut entry);
            while found != 0 {
                if entry.th32OwnerProcessID == child.id() {
                    let thread = own(OpenThread(
                        THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                        0,
                        entry.th32ThreadID,
                    ))?;
                    if GetProcessIdOfThread(thread.as_raw_handle()) != child.id() {
                        return Err(io::Error::other("入口线程归属变化"));
                    }
                    if ResumeThread(thread.as_raw_handle()) != 1 {
                        return Err(io::Error::other("入口线程未按预期恢复"));
                    }
                    return Ok(());
                }
                entry.dwSize = size_of::<THREADENTRY32>() as u32;
                found = Thread32Next(snapshot.as_raw_handle(), &mut entry);
            }
            Err(io::Error::other("入口线程不存在"))
        }
    }
}
impl Tree {
    pub(super) fn active(&self) -> io::Result<bool> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut stats = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: 输出缓冲区对应查询类型，句柄由 self 持有。
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                ptr::addr_of_mut!(stats).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stats.ActiveProcesses != 0)
    }

    pub(super) fn stop(&self, _child: &mut Child) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: 此匿名作业只含当前调用及其后代，绝不按进程名称或历史 PID 清理。
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
