# Deployment

The bot runs on AWS Lambda. Telegram sends each update to the function's URL (a webhook), together with a secret that proves where it comes from. [`template.yaml`](../template.yaml) describes everything in AWS except the two secrets.

You need the [AWS CLI](https://docs.aws.amazon.com/cli/latest/userguide/getting-started-install.html) and the [SAM CLI](https://docs.aws.amazon.com/serverless-application-model/latest/developerguide/install-sam-cli.html), signed in to the AWS account and with a default region, and what is needed to [build the package](../CONTRIBUTING.md#building-the-lambda-package).

Run all the commands in the same terminal, from the root of the repository.

## 1. Create the secrets

Do this only once. Copy the bot token from [BotFather](https://t.me/BotFather) and paste it when asked:

```sh
read -rsp "Bot token: " TOKEN
SECRET=$(openssl rand -hex 32)

aws ssm put-parameter --type SecureString --name /citadorbot/token --value "$TOKEN"
aws ssm put-parameter --type SecureString --name /citadorbot/webhook-secret --value "$SECRET"
```

In later sessions, read them back:

```sh
TOKEN=$(aws ssm get-parameter --with-decryption --name /citadorbot/token --query Parameter.Value --output text)
SECRET=$(aws ssm get-parameter --with-decryption --name /citadorbot/webhook-secret --query Parameter.Value --output text)
```

The bot reads the secrets when an instance of the function starts. To change one, add `--overwrite` to its `put-parameter` command. To use the new value at once, change the function's `Description` in `template.yaml` and deploy, which replaces the running instances. After changing the webhook secret, register the webhook again too.

## 2. Deploy

```sh
cargo lambda build --locked --release --x86-64 --output-format zip
sam deploy --stack-name citadorbot-rust --resolve-s3 --capabilities CAPABILITY_IAM
```

Do not use `citadorbot` as the stack name while the Python bot is still in AWS. That is the name of its stack, and deploying to it would remove the Python bot and the way back to it.

For a bot with another username, such as one for testing, use another stack name and other secrets, and add `--parameter-overrides BotUsername=... TokenParameter=... WebhookSecretParameter=...`.

Then get the names of what was created:

```sh
output() {
    aws cloudformation describe-stacks --stack-name citadorbot-rust \
        --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue" --output text
}
URL=$(output WebhookUrl)
FUNCTION=$(output FunctionName)
LOGS=$(output LogGroup)
```

Deploying does not change which bot answers on Telegram until you register the webhook for the first time. After that, each deployment goes live immediately.

## 3. Register the webhook

Before the first time, **write down the current URL**, because you need it to go back to the previous bot:

```sh
echo "url = \"https://api.telegram.org/bot$TOKEN/getWebhookInfo\"" | curl --config -
```

Then register the new one:

```sh
curl --config - <<END
url = "https://api.telegram.org/bot$TOKEN/setWebhook"
data-urlencode = "url=$URL"
data-urlencode = "secret_token=$SECRET"
data-urlencode = "allowed_updates=[\"message\"]"
END
```

Passing the URL through `--config` keeps the token out of the list of running processes.

## 4. Check the result

1. Without the secret, the function must answer 401:

    ```sh
    curl --silent --output /dev/null --write-out '%{http_code}\n' --data '{}' "$URL"
    ```

2. On Telegram, try `/start`, `/quote` with and without context, a forwarded message, and a message from someone without a profile photo.

3. Each update must be one line in the log, with no `error`:

    ```sh
    aws logs tail "$LOGS" --since 10m
    ```

    The `REPORT` lines have the memory used and, after a cold start, the `Init Duration`. Compare them with the [measurements](#measurements).

4. `getWebhookInfo`, from step 3, must show no recent `last_error_message`.

The bot answers Telegram with success even when it fails to process an update, because otherwise Telegram would send it again and again. So look for failures in the log, where they have `"outcome":"failed"`.

## Rolling back

Neither way needs a build.

**To a previous version of this bot.** Every deployment publishes a version of the function and keeps the older ones. The URL calls the version that the `live` alias points to. List the versions, and point the alias to the one you want:

```sh
aws lambda list-versions-by-function --function-name "$FUNCTION" \
    --query 'Versions[].[Version,LastModified]' --output table
aws lambda update-alias --function-name "$FUNCTION" --name live --function-version 1
```

The next deployment of a change points the alias to its new version.

**To the Python bot.** Keep its function in AWS until the Rust bot has proved itself. To go back, register the URL that you wrote down in step 3:

```sh
curl --config - <<END
url = "https://api.telegram.org/bot$TOKEN/setWebhook"
data-urlencode = "url=the URL you wrote down"
END
```

## Measurements

`python3 tests/package/check.py` runs the package in the image of its Lambda runtime, with 128 MB of memory and the 0.072 vCPU that Lambda gives to that size, against fake servers on the same computer. Four runs on a cloud machine gave:

| | Time | Peak memory of the process |
| --- | --- | --- |
| Cold start, answering `/start` | 0.42 to 0.53 s | 12 MB |
| `/start` after that | under 0.1 s | 12 MB |
| Short quote with a photo | 0.2 to 0.3 s | 15 MB |
| 4,096 characters with a photo | 0.5 to 0.7 s | 15 MB |
| 4,096 characters in 2,048 lines, with a photo | 1.0 to 1.2 s | 17 MB |
| 4,096 characters with the longest possible context and a photo | 0.6 to 0.9 s | 17 MB |

The cold start includes reading the secrets through TLS. On AWS, add the time that the network takes, one TLS connection to Telegram for each update, and the time that Lambda takes to fetch the package (4.3 MB). Lambda also counts its own runtime in the memory that it reports.

## Cost

The function has the smallest memory size that Lambda offers, and function URLs and standard SSM parameters are free. What is billed is the number of updates, the running time, the log and the storage of the packages. The free tier of Lambda includes one million requests and, with 128 MB, 3.2 million seconds of running time each month.
