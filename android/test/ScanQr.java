import android.app.Instrumentation;
import android.app.admin.DevicePolicyManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.PersistableBundle;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.Iterator;
import org.json.JSONObject;

/**
 * What Google's set-up wizard does after it scanned a QR code: hands its content to Android. The
 * simulated tablets have no such wizard. Runs as root with app_process, see test-qr.py.
 */
public class ScanQr {
    public static void main(String[] arguments) throws Exception {
        Looper.prepareMainLooper();
        Class<?> type = Class.forName("android.app.ActivityThread");
        Object thread = type.getMethod("systemMain").invoke(null);
        Context context = (Context) type.getMethod("getSystemContext").invoke(thread);

        // Android remembers that its set-up is over, whatever the settings say. Only for tests.
        DevicePolicyManager policies = context.getSystemService(DevicePolicyManager.class);
        try {
            policies.getClass().getMethod("forceUpdateUserSetupComplete", int.class).invoke(policies, 0);
        } catch (NoSuchMethodException android10) {
            policies.getClass().getMethod("forceUpdateUserSetupComplete").invoke(policies);
        }

        JSONObject code = new JSONObject(new String(Files.readAllBytes(Paths.get(arguments[0])), "UTF-8"));
        Intent intent = new Intent("android.app.action.PROVISION_MANAGED_DEVICE_FROM_TRUSTED_SOURCE")
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            .putExtra("android.app.extra.PROVISIONING_TRIGGER", 2); // a QR code
        for (Iterator<String> names = code.keys(); names.hasNext(); ) {
            String name = names.next();
            Object value = code.get(name);
            if (value instanceof JSONObject) {
                PersistableBundle bundle = new PersistableBundle();
                JSONObject inner = (JSONObject) value;
                for (Iterator<String> keys = inner.keys(); keys.hasNext(); ) {
                    String key = keys.next();
                    bundle.putString(key, inner.getString(key));
                }
                intent.putExtra(name, bundle);
            } else if (value instanceof Boolean) {
                intent.putExtra(name, (boolean) value);
            } else if (name.endsWith("COMPONENT_NAME")) {
                intent.putExtra(name, ComponentName.unflattenFromString((String) value));
            } else if (name.endsWith("WIFI_SSID")) {
                // In Google's example for QR codes the name has no quotes, but Android's set-up needs them.
                intent.putExtra(name, '"' + (String) value + '"');
            } else {
                intent.putExtra(name, (String) value);
            }
        }
        // Context.startActivity does not work here: Android does not know this process as an app.
        Class<?> binder = IBinder.class;
        Instrumentation.class.getMethod("execStartActivity", Context.class, binder, binder, String.class,
                Intent.class, int.class, Bundle.class)
            .invoke(new Instrumentation(), context, null, null, null, intent, -1, null);
        System.out.println("scanned");
        System.exit(0);
    }
}
