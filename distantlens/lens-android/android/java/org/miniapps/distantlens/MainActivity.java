package org.miniapps.distantlens;

import android.app.NativeActivity;
import android.os.Build;

/**
 * Activité de Distantlens : la NativeActivity (l'interface est en Rust),
 * plus ce qui demande l'API Java. Rust appelle les méthodes publiques par
 * JNI, depuis son fil.
 */
public class MainActivity extends NativeActivity {
    /** Nom de l'appareil, tel que choisi dans les paramètres d'Android (sinon le modèle). */
    public String deviceName() {
        String name = null;
        try {
            name = android.provider.Settings.Global.getString(getContentResolver(), "device_name");
        } catch (Exception ignored) {
        }
        if (name == null || name.trim().isEmpty()) {
            try {
                name = android.provider.Settings.Secure.getString(getContentResolver(), "bluetooth_name");
            } catch (Exception ignored) {
            }
        }
        if (name == null || name.trim().isEmpty()) name = Build.MODEL;
        return name;
    }
}
