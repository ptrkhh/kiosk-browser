package io.github.ptrkhh.kiosk

import android.Manifest
import android.app.Activity
import android.app.ActivityManager
import android.app.admin.DevicePolicyManager
import android.app.admin.SystemUpdatePolicy
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Build
import android.os.UserManager
import android.provider.Settings.Global

/**
 * Keeps people in the kiosk. As the tablet's "device owner" the app locks it completely. Without
 * that it only pins the screen, which Android asks about and lets people undo.
 */
object Lock {
    private fun policies(context: Context) = context.getSystemService(DevicePolicyManager::class.java)
    private fun admin(context: Context) = ComponentName(context, AdminReceiver::class.java)

    private fun home(context: Context) = ComponentName(context, "${context.packageName}.Home")

    /** From now on the app can be the home screen. */
    fun offerHome(context: Context) = context.packageManager.setComponentEnabledSetting(
        home(context), PackageManager.COMPONENT_ENABLED_STATE_ENABLED, PackageManager.DONT_KILL_APP,
    )

    fun isOwner(context: Context) = policies(context).isDeviceOwnerApp(context.packageName)

    /** The rules of the full lock; nothing without device owner. Again at every start: they are cheap. */
    fun prepare(context: Context) {
        if (!isOwner(context)) return
        val policies = policies(context)
        val admin = admin(context)
        policies.setLockTaskPackages(admin, arrayOf(context.packageName))
        policies.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
        offerHome(context)
        val home = IntentFilter(Intent.ACTION_MAIN).apply {
            addCategory(Intent.CATEGORY_HOME)
            addCategory(Intent.CATEGORY_DEFAULT)
        }
        policies.addPersistentPreferredActivity(admin, home, home(context))
        policies.setKeyguardDisabled(admin, true)
        // The notifications lead to the settings, and after a restart the lock needs a moment.
        policies.setStatusBarDisabled(admin, true)
        // Safe boot starts without the kiosk. Error dialogs would stay on the screen.
        policies.addUserRestriction(admin, UserManager.DISALLOW_SAFE_BOOT)
        policies.addUserRestriction(admin, UserManager.DISALLOW_SYSTEM_ERROR_DIALOGS)
        // Android's own updates, with their restart, between 2 and 4 at night.
        policies.setSystemUpdatePolicy(admin, SystemUpdatePolicy.createWindowedInstallPolicy(120, 240))
    }

    /** With the full lock the app gives itself what the settings allow; setup-usb does it otherwise. */
    fun grant(context: Context, permissions: List<String>) {
        if (!isOwner(context)) return
        for (permission in permissions) {
            policies(context).setPermissionGrantState(
                admin(context), context.packageName, permission,
                DevicePolicyManager.PERMISSION_GRANT_STATE_GRANTED,
            )
        }
    }

    fun isHome(context: Context): Boolean {
        val home = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        val found = context.packageManager.resolveActivity(home, PackageManager.MATCH_DEFAULT_ONLY)
        return found?.activityInfo?.packageName == context.packageName
    }

    fun has(context: Context, permission: String) =
        context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    val localNetwork =
        if (Build.VERSION.SDK_INT >= 37) listOf(Manifest.permission.ACCESS_LOCAL_NETWORK) else emptyList()

    private fun mode(context: Context) = context.getSystemService(ActivityManager::class.java).lockTaskModeState

    /** The full lock, or a pinned screen if the tablet cannot have that. */
    fun isOn(context: Context) = when (mode(context)) {
        ActivityManager.LOCK_TASK_MODE_NONE -> false
        ActivityManager.LOCK_TASK_MODE_PINNED -> !isOwner(context)
        else -> true
    }

    /** False if it needs another try: Android refuses while another page is still in front. */
    fun on(activity: Activity): Boolean {
        if (isOn(activity)) return true
        try {
            if (mode(activity) == ActivityManager.LOCK_TASK_MODE_PINNED) activity.stopLockTask()
            activity.startLockTask()
            return true
        } catch (e: IllegalArgumentException) {
            Core.log("warn", "Android did not lock the tablet yet: ${e.message}")
            return false
        }
    }

    fun off(activity: Activity) {
        if (mode(activity) != ActivityManager.LOCK_TASK_MODE_NONE) activity.stopLockTask()
        if (isOwner(activity)) policies(activity).setStatusBarDisabled(admin(activity), false)
    }

    /** Gives the tablet back: no owner, no rules. */
    fun release(context: Context) {
        if (!isOwner(context)) return
        val policies = policies(context)
        policies.clearPackagePersistentPreferredActivities(admin(context), context.packageName)
        policies.setKeyguardDisabled(admin(context), false)
        policies.setStatusBarDisabled(admin(context), false)
        policies.clearUserRestriction(admin(context), UserManager.DISALLOW_SAFE_BOOT)
        policies.clearUserRestriction(admin(context), UserManager.DISALLOW_SYSTEM_ERROR_DIALOGS)
        policies.setSystemUpdatePolicy(admin(context), null)
        @Suppress("DEPRECATION") // the only way without deleting everything on the tablet
        policies.clearDeviceOwnerApp(context.packageName)
    }

    // After the staff exit the kiosk stays away until the tablet restarts or somebody opens the
    // app, although it is still the home app.
    private fun state(context: Context) = context.getSharedPreferences("exit", Context.MODE_PRIVATE)
    private fun boot(context: Context) = Global.getInt(context.contentResolver, Global.BOOT_COUNT, 0)

    /** Only once after every start of the tablet. */
    fun isFirstStart(context: Context): Boolean {
        val boot = boot(context)
        if (state(context).getInt("seen", -1) == boot) return false
        state(context).edit().putInt("seen", boot).commit()
        return true
    }

    /** Written at once: the process often ends right after. */
    fun setExited(context: Context, exited: Boolean) {
        state(context).edit().putInt("boot", if (exited) boot(context) else -1).commit()
    }

    fun hasExited(context: Context) = state(context).getInt("boot", -1) == boot(context)

    /** The tablet's normal home screen, or its settings if it has none. */
    fun openTablet(context: Context) {
        val home = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        val other = context.packageManager.queryIntentActivities(home, 0)
            .map { it.activityInfo }
            .filter { it.packageName != context.packageName }
            .maxByOrNull { it.packageName != "com.android.settings" }
        val intent = other?.let { home.setClassName(it.packageName, it.name) }
            ?: Intent(android.provider.Settings.ACTION_SETTINGS)
        context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
