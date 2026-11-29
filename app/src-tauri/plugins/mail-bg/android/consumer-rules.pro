# Функции JNI ищутся по имени класса и методов, режим приходит в поля по их именам.
-keep class io.github.primusfixer.yashik.mail.Native { *; }
-keep class io.github.primusfixer.yashik.mail.MailPlugin { *; }
-keep class io.github.primusfixer.yashik.mail.ApplyArgs { *; }
