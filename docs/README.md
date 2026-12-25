# Karasu Setup

Karasu uygulamalarını kuran, güncelleyen, onaran ve kaldıran ortak Windows yükleyicisi. Rust, AGPL-3.0, yalnız 64 bit Windows. İlk kullanacak uygulama Karasu DPI.

**Durum (2026-12-24):** Karasu DPI 26.12.3 buna bağlandı. Kullanıcı gerçek bilgisayarda kurdu, "Open" ile açtı, kaldırdı ve yeniden kurdu; sorun çıkmadı. "Start with Windows" açıkken 26.12.2'den geçiş de gerçek bilgisayarda denendi: görev yeni yere çevrildi, eski kopya silindi. Denenmeyenler: oturum açılışında başlama, yarıda kesilen gerçek kurulum. Herkese açık depo: github.com/trgtefecngz/karasu-setup; `karasu-dpi-26.12.3` etiketi o sürümün yükleyicisidir.

## Çerçeve (kullanıcı onayladı, 2026-12-23)
- Tek indirilen EXE: kurma, güncelleme, onarma, kaldırma. Başlat menüsü ve Windows'un "Yüklü uygulamalar" listesi.
- **Kaldırmanın tamamı yükleyicide.** Uygulamanın temizlik veya kapatma komutu yok; yükleyici uygulamanın EXE'lerini çalıştırmaz. Tek istisna: kurma, güncelleme veya onarma bittikten sonra kullanıcı "Open" düğmesine basarsa (kural 10).
- Ortak çekirdek uygulama adı bilmez. Yeni uygulama yalnız bir tanım dosyası ve paket ekler.
- İlk sürümde yok: Karasu Hub, kod imzası, internetten güncelleme, kullanıcı klasörlerindeki (`%APPDATA%`) veriyi silme.
- Sonradan eklendi (2026-12-24, ilk gerçek kullanımdan önce): bitiş ekranından uygulamayı açma ve "uygulama açık" ekranı.

## Bozulmayacak kurallar
1. Klasör yolları Windows'un bulunduğu sürücüden kurulur (`Program Files`, `ProgramData`); komut satırı, ortam değişkeni ve kayıt defterinden alınmaz. `SHGetKnownFolderPath` kullanılmaz, çünkü ortam değişkenlerine bakıyor. Açılışta ortam boşaltılıp Windows'un ihtiyaç duyduğu birkaç değişken yeniden yazılır.
2. Yalnız tanımda adı geçen dosyalar silinir. Özyinelemeli silme yok. Bağlantı (symlink/junction) izlenmez; `Program Files` içindeki yerimizde bağlantı veya başkasının yazabildiği klasör, Başlat menüsünde bağlantı varsa başlamadan durulur. (Başlat menüsünün izinlerine bakılmaz: Windows onu yalnız yöneticilere yazdırır.) `ProgramData` klasörünü herkes önceden açabildiği için oradaki güvenilmeyen klasöre dokunulmaz, adı söylenir, kaldırmanın geri kalanı yapılır (yoksa uygulama hiç kaldırılamazdı).
3. Yeni sürüm diskte tam ve denetlenmiş olmadan eskisine dokunulmaz. İşlem kaydı `Committed` olana kadar her yol eski sürüme, ondan sonra yeni sürüme çıkar.
4. Uygulama zorla kapatılmaz. WinDivert hizmetine ve sürücüsüne dokunulmaz. "Uygulama açık" (kod 11) belirtileri kurma, güncelleme, onarma, kaldırma ve bekleme ekranı için aynıdır: uygulamanın kilidi, kurulu EXE/DLL'leri, `[[old-program]]` klasöründe çalışan program ve `old-mutex` adlarından biri (`OpenMutexW`, yalnız `SYNCHRONIZE`; izin verilmezse de açık sayılır).
5. Kullanımdaki dosyanın asıl adı yeniden başlatmada silmeye verilmez; yalnız benzersiz yeni ad verilir.
6. Betik, `cmd` ve geçici klasör yok.
7. Çıkış kodlarının anlamı değişmez.
8. `installed.json` veya işlem kaydına alan eklenirse `format` artırılır; eski yükleyici yeni biçime dokunmaz. `open-when-done` ve `old-mutex` bu yüzden ikisine de yazılmaz (`Manifest::stored`); yalnız paketten okunur.
9. Eski işlem kaydı kapanmadan yenisi yazılmaz.
10. Uygulama yalnız şöyle başlatılır (`core/src/open.rs`): tanım `open-when-done` diyorsa, sonuç tam başarılıysa (kaldırmada, yarım veya başarısız sonuçta ve `--silent` ile asla; eski sürümün hâlâ çalışabileceğini veya başlayabileceğini söyleyen notla da değil: kullanımda dosya, güvenilmeyen klasör, "Start with Windows" eskide kaldı veya kapandı — `Outcome::whole`) ve kullanıcı düğmeye basarsa; yalnız `Program Files` altındaki kurulu EXE; klasörler güvenilir; EXE'nin özeti kurulu listeyle aynı ve dosya, süreç oluşana kadar yazma ve silme paylaşımı olmadan açık tutulur; uygulama adı olarak tam yol (kabuk ve arama yolu yok), argüman yok, normal bir yönetici başlatmasının ortamı (`CreateEnvironmentBlock`, yükleyicinin süreç belirteciyle; yükleyicinin kendi değişkenleri aktarılmaz, ortam kurulamazsa başlatılmaz), çalışma klasörü `System32`, devredilen tutamaç yok. Yükleyicinin uygulama kilidini tutuşu o anda bitmiştir. Başlamazsa tek cümle söylenir, kurulum olduğu gibi kalır.

## Klasörler
| Yer | Ne |
|---|---|
| `core/` | Bütün iş. `install.rs` kurma ve geri dönüş, `open.rs` bitince uygulamayı açma, `remove.rs` kaldırma, `definition.rs` tanım ve denetimi, `package.rs` paket, `secure.rs` klasör güveni, `autostart.rs` eski görevin çevrilmesi, `system.rs` Windows (ve testler için taklidi) |
| `core/tests/windows.rs` | Tasarımın dayandığı Windows davranışları |
| `core/tests/flow.rs` | Bütün akışlar; her adımda hata ve her adımda kesilme |
| `setup/` | Pencere ve sessiz komutlar. `trial` özelliği: yönetici izinsiz, yalnız yanındaki `Trial PC` klasöründe çalışır; yayımlanan sürüme girmez |
| `pack/` | Tanım + dosyalar → tek EXE ve SHA-256 |
| `scripts/make-notices.mjs` | `THIRD_PARTY_NOTICES.txt`; bağımlılık değişince çalıştırılır |
| `sample/` | Zararsız örnek uygulama ve örnek tanım |

Diskte: uygulama `Program Files\Karasu\<Ad>`, kurulu yükleyici `Program Files\Karasu\Setup\<kimlik>` (`setup.exe`, `package.bin`, `installed.json`), iş sırasında `Setup\state` (yalnız yöneticiler okuyabilir).

## Komutlar
```
cargo test                                         çekirdek testleri
cargo test -p karasu-setup --features trial        komut satırı testi (özelliksiz sürüm yönetici izni ister)
powershell -File scripts/make-trial.ps1            iki zararsız yükleyici (`-pretend-setup.exe`): paket\deneme
node scripts/check-trial.mjs                       o ikisini uçtan uca dener (sahte DLL testi dahil)
node scripts/check-exe.mjs setup.exe [--trial]      bitmiş yükleyicinin iznine ve DLL korumasına çalıştırmadan bakar
```
Gerçek yükleyici:
```
cargo run --release -p karasu-pack -- --definition app.toml --files klasör --icon app.ico --out paket
```

## Pencere
- Uygulama açıksa ekran, saatin yanındaki simgeye (gizliyse `^` arkasında) sağ tıklayıp Quit seçmeyi söyler. Uygulama kapanınca yükleyici kendisi devam eder (400 ms'de bir bakar); kurma, güncelleme, onarma ve kaldırmada aynı. Bekleme, işin durduğu belirtilerin aynısına bakar (kural 4). Uygulama zorla kapatılmaz. Metin tepsi uygulaması için yazıldı.
- Bitiş ekranındaki "Open <ad>" uygulamayı açar ve yükleyiciyi kapatır.

## Sessiz çalıştırma
`--install | --repair | --uninstall [--delete-settings]` ve `--silent`. `--delete-settings` yoksa ayarlar korunur. Standart çıktıda tek satır JSON: `{"format":1,"code":…,"notes":[…]}`.

| Kod | Anlamı |
|---|---|
| 0 | tamam |
| 2 | yanlış komut |
| 10 | kullanıcı vazgeçti |
| 11 | uygulama açık |
| 12 | daha yeni sürüm kurulu |
| 13 | kaldırma yarım, yeniden denenebilir |
| 14 | güvenlik nedeniyle durdu, hiçbir şey değişmedi |
| 15 | yükleyici dosyası bozuk |
| 16 | olmadı, her şey eskisi gibi |
| 17 | başka bir yükleyici çalışıyor |
| 18 | kurulu değil |
| 19 | yarıda kaldı; yükleyici yeniden açılınca toparlar |
| 3010 | tamam, ama uygulamanın dosyaları yeniden başlatma bekliyor |

Yalnız yükleyicinin kendi dosyası yeniden başlatma bekliyorsa kod 0'dır, dosya `notes` içinde yazılır.

## Tanım dosyası
Örnek: `sample/karasu-sample.toml`. Tanım **uygulamanın kendi deposunda** durur ve sürümüyle güncellenir.

| Alan | Anlamı |
|---|---|
| `id` | değişmez kimlik, `karasu` ile başlar |
| `name` | görünen ad ve klasör adı. Sonradan değişirse güncelleme reddedilir |
| `publisher`, `version`, `exe`, `website` | `version`: `26.12.3` veya `26.12.3-trial2`; ekteki rakamlar sayı olarak sıralanır (`trial9` < `trial10`), her deneme yeni bir numara alır. `website` isteğe bağlı |
| `lock` | uygulamanın açıkken `LockFileEx` ile kilitlediği, ProgramData altındaki dosya |
| `open-when-done` | isteğe bağlı, varsayılan `false`. Bitiş ekranında uygulamayı açan düğme (kural 10). Uygulama yükleyicinin yönetici haklarıyla başlar: **yalnız kendisi zaten yönetici hakkı isteyen uygulamalarda kullanılır.** İlk `[[data]]` satırından önce yazılır |
| `old-mutex` | isteğe bağlı. Kilit dosyasından önceki sürümlerin açıkken tuttuğu mutex adları, `Global\Karasu…` biçiminde. İlk `[[data]]` satırından önce yazılır |
| `[[data]]` | ProgramData klasörü: `files`, `settings` (korunabilir), `loaded` (Windows'un tutabileceği sürücü dosyaları). Üst klasör önce yazılır |
| `[[old-program]]` | eski sürümlerin Program Files klasörü |
| `[autostart]` | `task`, `arguments`, `old-exe` (eski görevin başlattığı EXE) |

Adlarda `#` bir rakam, `{n}` bir veya daha çok rakamdır. Klasörlerin ilk parçası `karasu` ile başlamalı.

## Karasu DPI nasıl bağlanır
Bağlandı (26.12.3). Sağlanan koşullar:
1. "Start with Windows" kurulu EXE'yi göstersin (`Program Files\Karasu\Karasu DPI\karasu-dpi.exe`), kopya çıkarmasın. Kurulu EXE `Program Files\KarasuDPI` klasörüne hiçbir şey yazmasın.
2. Tanım dosyası depoya konsun ve "uygulamanın yazdığı her yol tanımda var mı" testi eklensin. Dosya yerleri değişirse tanım da aynı değişiklikte güncellensin.

Tanım Karasu DPI deposundadır: `packaging/karasu-dpi.toml`; koda karşı `src/definition_test.rs` ile denetlenir.

Paketlenecek dosyalar: `karasu-dpi.exe`, `LICENSE`, `THIRD_PARTY_NOTICES.txt`, README'ler, `docs\TROUBLESHOOTING.md`. AGPL gereği kaynak paketi ayrıca yayımlanır; yükleyicinin kaynağı da.

## Öğrenilenler (denenmiş)
- Çalışan EXE'nin **klasörü taşınabiliyor**; taşınmanın başarısı "uygulama kapalı" demek değil. Bu yüzden EXE'ye yazma izni istenir (çalışıyorsa hata 32) ve kenara taşındıktan sonra yeniden bakılır.
- Yalnız öznitelik isteyen tutamaç (`READ_CONTROL | FILE_READ_ATTRIBUTES`) klasörü yerinde **tutmuyor**; `FILE_LIST_DIRECTORY` veya `DELETE` gerekiyor. Karasu DPI'daki `secure::check` açıklaması bu konuda yanlış.
- Açık bir dosya, silme paylaşımı olsa bile, klasörünün taşınmasını engelliyor.
- `advapi32.dll` içindeki `SystemFunction036` adı EXE'de geçerse Windows `CRYPTBASE.dll` dosyasını `main`'den önce EXE'nin yanında arıyor (Karasu DPI'da bulundu). Bizde bugün geçmiyor; `advapi32.dll` yine de gecikmeli yükleniyor.
- Silinmiş bir alt klasörün tutamacı açıkken üst klasör boş sayılmıyor.

## Sınırlar
- Kaldırma, "Start with Windows" görevini okuyamazsa bunu söyler ve sürer (herkes o klasöre aynı adla bir dosya koyabilir). Uygulamanın kendi görevini yönetici her zaman okuyabilir.
- `old-mutex` adında bir mutex'i her kullanıcı açabilir; kurma ve kaldırma o zaman "uygulama açık" deyip bekler. Hiçbir şey bozulmaz.
- Kaldırma, veri klasörünün yanındaki `<klasör>.untrusted-*` klasörlerini (uygulamanın kenara çektikleri) yalnız adıyla söyler; açmaz, silmez.
- İmza yok: Windows "bilinmeyen yayıncı" der, Akıllı Uygulama Denetimi açıksa tümden engelleyebilir. Özet bozulmayı yakalar, sahteciliği yakalamaz. Paketin tamamının ve geride kalan yükleyicinin özeti `SUMS` kaynağındadır (`pack` koyar); uygulamanın dosyalarının özeti ayrıca paketin içindedir. `SUMS` olmayan yükleyici çalışmaz.
- Elektrik tam klasörler yer değiştirirken kesilirse uygulama açılmaz; yükleyici yeniden açılınca eski sürüm döner.
- Kurulu yükleyici kendini kaldırınca `Karasu\Setup\removed-….exe` yeniden başlatmaya kadar kalır.
- İşlem kaydı okunamayacak kadar bozulursa içindekiler `Karasu\Setup\state\unreadable-…` altında bırakılır ve yeri söylenir.
- `ProgramData` başka yere bağlantıyla taşınmışsa oradaki veriye dokunulmaz.
- Kesilen bir geçişte görev yeniden kurulduktan hemen sonra kullanıcı "Start with Windows" ayarını kapatırsa, sonraki yükleyici onu bir kez daha açabilir.
- Bir program veri klasörümüzü paylaşımsız açık tutarsa kurma ve kaldırma o sürece durur ve klasörü söyler. Bilerek böyle: kilidi görmezden gelmek, açık uygulamanın üstüne kurmaya yol açabilirdi.
- Eski görev yalnız tam uygulamanın yaptığı gibiyse (tek eylem, tek kullanıcı, yönetici yetkisi) çevrilir; değilse eski sürüm kalır ve söylenir. Görev Zamanlayıcı'da kapatılmış görev kapalı çevrilir; geçiş tam o arada kesilirse açık döner.
- Her kullanıcı kurulu EXE'yi okuyup açık tutabilir ve işi geciktirebilir; hiçbir şey bozulmaz.

## Denetim (2026-12-23)
Kodu yazmayan denetçi üç tur baktı: `98ec954` kaldı, `d2f0b92` yalnız deneme sürümü için geçti, `8800949` ilk gerçek deneme için de geçti. Sonraki tek kod değişikliği küçük: başlamadan duran bir kaldırma, yarım kalmış görevi artık unutmuyor (testi var, ayrıca denetlenmedi).

"Open" düğmesi ve bekleme ekranı bu denetimden **sonra** eklendi; denetçi bakmadı.

**İlk gerçek denemenin koşulları:**
1. EXE son koddan üretilsin; `check-trial.mjs` ve gerçek EXE'de `check-exe.mjs` geçsin.
2. Bilgisayarda Karasu DPI varsa önce `C:\ProgramData\KarasuDPI` ve zamanlanmış görevi yedeklensin. Başarılı kurulum eski kopyayı siler ve görevi çevirir; geri dönüşü yoktur.
3. Önce kaldırılabilir bir deneme sürümüyle: kur, onar, güncelle, kaldır, yeniden başlat. Her adımda klasör sahibi ve izinleri, Windows listesi, görev ve kalanlar kontrol edilsin.
4. O zaman görülecekler: yönetici sahipli klasörlerin kabulü, HKLM, `schtasks` ile başka kullanıcının SID'i, yeniden başlatmada silme, yüklü gerçek sürücü, "Open" düğmesinin yönetici haklarıyla başlatması. Karasu DPI'ın `create_dir_all` ile açtığı klasörlerin sahibi Administrators değilse kaldırmada kalırlar ve adları söylenir.

**Yayın öncesi denetim (2026-12-24, `84b1711`):** kritik veya yüksek bulgu yok; "Open" düğmesi ve bekleme ekranı da bakıldı. Dört küçük bulgudan ikisi (eski görevin tanınması, kapalı görevin açılması) düzeltildi, ikisi yukarıda sınır ve kural olarak yazıldı. Geçmişteki ad, kullanıcının GitHub profilinde herkese açık olan addır; öyle kalması kullanıcının kararıdır.

**Denetim (2026-12-25, `c919521`, yani yayımlanan 26.12.3'ün yükleyicisi):** kritik veya yüksek bulgu yok, bir orta ve beş düşük bulgu. Düzeltilenler (dal `fix/audit-2026-12-25`):
- Bozuk indirmede paketin başı ve geride kalan yükleyici denetlenmiyordu: artık `SUMS`. Kurulu kopya onarırken paketi listesiyle karşılaştırır; kaldırma listeye göre yürür.
- Okunamayan görev kaldırmayı durdurmaz.
- Yarıda kesilen kurulumdan sonra Windows listesinden açılan yükleyici takılmaz: çalışan kendi kopyası kenara taşınır, eski sürüm döner.
- Kesilmeden sonra ilk sayfa (`state`) geri dönülecek sürümü gösterir; "Repair" önerip "kurulu değil" demez.
- Zararsız deneme yükleyicisinin adı `-pretend-setup.exe`; `-trial-setup.exe` yalnız sürümü `-trial` olan gerçek yükleyicidir.
- Deneme numaraları sayı olarak sıralanır.

Bu düzeltmelere bağımsız denetçi baktı: küçük noktalarla geçti; ikisi sonradan düzeltildi (testli, yeniden denetlenmedi). Bırakılan: kesilmeden sonra Windows listesinden açılan yükleyicinin ilk sayfası yine "Repair" ya da "Update" önerir, basınca indirilen dosyayı açmasını söyler.

Bakılıp bırakılan (yalnız şüphe): `secure.rs` içindeki `WRITE`, `FILE_WRITE_ATTRIBUTES` iznini saymaz.

## Sırada
1. Her yayında yükleyicinin kullanılan hâli etiketlenir (AGPL).
2. Sonraki sürümler: uygulamadan güncelleme (indirilen yükleyicinin doğrulanmasıyla), kod imzası, Karasu Hub.
